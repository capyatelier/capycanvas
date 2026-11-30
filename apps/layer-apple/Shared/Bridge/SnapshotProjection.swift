import Foundation
import CoreFoundation
import Observation

/// A stable observation identity, separate from the immutable snapshot value.
/// UI mutation stays on the main actor; no mutable payload crosses queues.
@MainActor final class SnapshotSignal: Observable {
    private let registrar = ObservationRegistrar()
    private var revision: UInt64 = 0
    private var value: UInt64 { registrar.access(self, keyPath: \.value); return revision }
    func read() { _ = value }
    func publish() { registrar.withMutation(of: self, keyPath: \.value) { revision &+= 1 } }
}

/// A live, main-actor field reader for SwiftUI. Each subscript returns immutable
/// JSON and tracks that field; `json` snapshots the whole object and tracks all
/// its fields. A child retaining this reader gets fresh data when invalidated,
/// while a retained JSON value always keeps its original data. Stage related
/// readers before publishing so observers see one coherent editor state.
@MainActor final class SnapshotProjection {
    private(set) var unobserved = JSON()
    private var fields: [String: SnapshotSignal] = [:]
    private let all = SnapshotSignal(), empty = SnapshotSignal()
    private var wholeWasRead = false
    var json: JSON { wholeWasRead = true; all.read(); return unobserved }
    var isNull: Bool { empty.read(); return unobserved.isNull }
    subscript(_ key: String) -> JSON {
        if fields[key] == nil { fields[key] = SnapshotSignal() }
        fields[key]!.read()
        return unobserved[key]
    }
    func stage(_ next: JSON, candidates: Set<String>? = nil) -> [SnapshotSignal] {
        precondition(next.isNull || next.raw is NSDictionary, "A projection root must be an object or null")
        let nullChanged = unobserved.isNull != next.isNull
        let checked = nullChanged ? nil : candidates
        var changed: [SnapshotSignal] = []
        for (key, signal) in fields where checked == nil || checked!.contains(key) {
            let before = JSON.member(unobserved.raw, key), after = JSON.member(next.raw, key)
            guard (before == nil) != (after == nil)
                || !Self.equal(before ?? NSNull(), after ?? NSNull()) else { continue }
            changed.append(signal)
        }
        if nullChanged { changed.append(empty) }
        if wholeWasRead {
            let wholeChanged: Bool
            if !changed.isEmpty || nullChanged {
                wholeChanged = true
            } else if let checked {
                wholeChanged = checked.contains { key in
                    let before = JSON.member(unobserved.raw, key), after = JSON.member(next.raw, key)
                    return (before == nil) != (after == nil) || !Self.equal(before ?? NSNull(), after ?? NSNull())
                }
            } else {
                wholeChanged = !Self.equal(unobserved.raw, next.raw)
            }
            if wholeChanged { changed.append(all) }
        }
        unobserved = next
        return changed
    }
    func stagePatch(_ updates: [String: JSON]) -> [SnapshotSignal] {
        var next = unobserved.object
        for (key, value) in updates { next[key] = value.raw }
        return stage(JSON(next), candidates: Set(updates.keys))
    }
    static func indexed(_ values: JSON) -> JSON {
        var result: [String: Any] = [:]
        for value in values.array where result[value["id"].string] == nil {
            result[value["id"].string] = value.raw
        }
        return JSON(result)
    }

    nonisolated static func equal(_ left: Any, _ right: Any) -> Bool {
        compare(left as AnyObject, right as AnyObject)
    }
    private nonisolated static func object(_ pointer: UnsafeRawPointer) -> AnyObject {
        Unmanaged<AnyObject>.fromOpaque(pointer).takeUnretainedValue()
    }
    private nonisolated static func compare(_ left: AnyObject, _ right: AnyObject) -> Bool {
        if left is NSNull || right is NSNull { return left is NSNull && right is NSNull }
        let type = CFGetTypeID(left)
        guard type == CFGetTypeID(right) else { return false }
        switch type {
        case CFBooleanGetTypeID(), CFStringGetTypeID(): return CFEqual(left, right)
        case CFNumberGetTypeID():
            return equalNumbers(unsafeDowncast(left, to: NSNumber.self), unsafeDowncast(right, to: NSNumber.self))
        case CFArrayGetTypeID():
            if left === right { return true }
            let a = unsafeBitCast(left, to: CFArray.self), b = unsafeBitCast(right, to: CFArray.self)
            let count = CFArrayGetCount(a)
            guard count == CFArrayGetCount(b) else { return false }
            return (0..<count).allSatisfy {
                compare(object(CFArrayGetValueAtIndex(a, $0)!), object(CFArrayGetValueAtIndex(b, $0)!))
            }
        case CFDictionaryGetTypeID():
            if left === right { return true }
            let a = unsafeBitCast(left, to: CFDictionary.self), b = unsafeBitCast(right, to: CFDictionary.self)
            let count = CFDictionaryGetCount(a)
            guard count == CFDictionaryGetCount(b) else { return false }
            return withUnsafeTemporaryAllocation(of: UnsafeRawPointer?.self, capacity: count) { keys in
                CFDictionaryGetKeysAndValues(a, keys.baseAddress, nil)
                for key in keys {
                    guard let key, CFGetTypeID(object(key)) == CFStringGetTypeID(),
                        let original = CFDictionaryGetValue(a, key), let value = CFDictionaryGetValue(b, key),
                        compare(object(original), object(value)) else { return false }
                }
                return true
            }
        default: return false
        }
    }
    private nonisolated static func equalNumbers(_ a: NSNumber, _ b: NSNumber) -> Bool {
        if a === b { return !a.doubleValue.isNaN }
        let aZero = a.doubleValue == 0, bZero = b.doubleValue == 0
        if aZero || bZero {
            return aZero && bZero && a.doubleValue.sign == b.doubleValue.sign
        }
        if let da = a as? NSDecimalNumber { return equalDecimal(da, b) }
        if let db = b as? NSDecimalNumber { return equalDecimal(db, a) }
        let aFloat = CFNumberIsFloatType(unsafeBitCast(a, to: CFNumber.self))
        let bFloat = CFNumberIsFloatType(unsafeBitCast(b, to: CFNumber.self))
        if aFloat && bFloat { return a.doubleValue == b.doubleValue }
        if !aFloat && !bFloat {
            let aNeg = a.doubleValue < 0, bNeg = b.doubleValue < 0
            return aNeg == bNeg && (aNeg ? a.int64Value == b.int64Value : a.uint64Value == b.uint64Value)
        }
        return aFloat ? equalIntegerAndFloat(b, a) : equalIntegerAndFloat(a, b)
    }
    private nonisolated static func equalDecimal(_ decimal: NSDecimalNumber, _ other: NSNumber) -> Bool {
        if let otherDecimal = other as? NSDecimalNumber { return decimal.decimalValue == otherDecimal.decimalValue }
        if !CFNumberIsFloatType(unsafeBitCast(other, to: CFNumber.self)) {
            let exact = other.doubleValue < 0 ? Decimal(other.int64Value) : Decimal(other.uint64Value)
            return decimal.decimalValue == exact
        }
        guard let exact = exactDecimal(from: other.doubleValue) else { return false }
        return decimal.decimalValue == exact
    }
    private nonisolated static func exactDecimal(from value: Double) -> Decimal? {
        guard value.isFinite, value != 0 else { return nil }
        let negative = value.sign == .minus
        let bits = value.bitPattern
        let rawExponent = Int((bits >> 52) & 0x7ff)
        var significand = bits & 0x000f_ffff_ffff_ffff
        var exponent = rawExponent == 0 ? -1074 : rawExponent - 1075
        if rawExponent != 0 { significand |= 0x0010_0000_0000_0000 }
        let trailing = significand.trailingZeroBitCount
        significand >>= trailing
        exponent += trailing
        var hi: UInt64 = 0, lo = significand
        var exp10 = 0
        if exponent < 0 {
            let places = -exponent
            guard places <= 55 else { return nil }
            for _ in 0..<places {
                let (p, nextLo) = lo.multipliedFullWidth(by: 5)
                let (q, high) = hi.multipliedFullWidth(by: 5)
                let (nextHi, overflow) = high.addingReportingOverflow(p)
                guard q == 0 && !overflow else { return nil }
                hi = nextHi; lo = nextLo
            }
            exp10 = -places
        } else {
            var shift = exponent
            while shift > 0 && significand % 5 == 0 {
                significand /= 5; shift -= 1; exp10 += 1
            }
            let width = 64 - significand.leadingZeroBitCount
            guard width + shift <= 128 else { return nil }
            if shift == 0 { (hi, lo) = (0, significand) }
            else if shift < 64 { (hi, lo) = (significand >> (64 - shift), significand << shift) }
            else { (hi, lo) = (significand << (shift - 64), 0) }
        }
        var magnitude = Decimal(lo)
        if hi != 0 {
            var highPart = Decimal(hi)
            var two64 = Decimal(UInt64(1) << 32) * Decimal(UInt64(1) << 32)
            var scaled = Decimal(), sum = Decimal()
            guard NSDecimalMultiply(&scaled, &highPart, &two64, .plain) == .noError,
                  NSDecimalAdd(&sum, &scaled, &magnitude, .plain) == .noError else { return nil }
            magnitude = sum
        }
        if exp10 != 0 {
            var scaled = Decimal()
            guard NSDecimalMultiplyByPowerOf10(&scaled, &magnitude, Int16(exp10), .plain) == .noError else { return nil }
            magnitude = scaled
        }
        if negative { magnitude.negate() }
        return magnitude.isNaN ? nil : magnitude
    }
    private nonisolated static func equalIntegerAndFloat(_ integer: NSNumber, _ float: NSNumber) -> Bool {
        let value = float.doubleValue
        guard value.isFinite, value.rounded(.towardZero) == value else { return false }
        if integer.doubleValue < 0 {
            return value < 0 && value >= Double(Int64.min) && Int64(value) == integer.int64Value
        }
        return value >= 0 && value < 0x1p64 && UInt64(value) == integer.uint64Value
    }
}
