import Foundation

/// Immutable transport values. Rust remains authoritative for models and actions.
struct JSON: @unchecked Sendable {
    let raw: Any
    init(_ raw: Any = NSNull()) { self.raw = raw }
    // Keep each container in its original representation. Decoded Foundation
    // dictionaries otherwise bridge every member on each UI field access;
    // sending Swift-created dictionaries through NSDictionary has the inverse cost.
    subscript(_ key: String) -> JSON {
        JSON(Self.member(raw, key) ?? NSNull())
    }
    subscript(_ index: Int) -> JSON {
        JSON(Self.element(raw, index) ?? NSNull())
    }
    var array: [JSON] { (raw as? [Any] ?? []).map(JSON.init) }
    var keys: [String] {
        if type(of: raw) is NSDictionary.Type { return (raw as! NSDictionary).allKeys.compactMap { $0 as? String } }
        return (raw as? [String: Any]).map { Array($0.keys) } ?? []
    }
    var object: [String: Any] { raw as? [String: Any] ?? [:] }
    var string: String { raw as? String ?? "" }
    var number: Double { (raw as? NSNumber)?.doubleValue ?? 0 }
    var optionalUInt: UInt64? { (raw as? NSNumber)?.uint64Value }
    var uint: UInt64 { optionalUInt ?? 0 }
    var bool: Bool { (raw as? NSNumber)?.boolValue ?? false }
    var isNull: Bool { raw is NSNull }
    func contains(_ key: String) -> Bool {
        Self.member(raw, key) != nil
    }
    func replacing(_ key: String, with value: JSON) -> JSON {
        var result = object; result[key] = value.raw; return JSON(result)
    }
    func encoded() throws -> String {
        String(decoding: try JSONSerialization.data(withJSONObject: raw, options: [.fragmentsAllowed]), as: UTF8.self)
    }
    var stableKey: String {
        (try? JSONSerialization.data(withJSONObject: raw, options: [.fragmentsAllowed, .sortedKeys]))
            .map { String(decoding: $0, as: UTF8.self) } ?? ""
    }
    static func decode(_ text: String) throws -> JSON {
        JSON(try JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed]))
    }
    static func member(_ container: Any?, _ key: String) -> Any? {
        guard let container else { return nil }
        if type(of: container) is NSDictionary.Type { return (container as! NSDictionary)[key] }
        return (container as? [String: Any])?[key]
    }
    static func element(_ container: Any?, _ index: Int) -> Any? {
        guard let container else { return nil }
        if type(of: container) is NSArray.Type {
            let values = container as! NSArray
            return index >= 0 && index < values.count ? values[index] : nil
        }
        let values = container as? [Any] ?? []
        return values.indices.contains(index) ? values[index] : nil
    }
}

struct HostFailure: Error, LocalizedError {
    let message: String
    var errorDescription: String? { message }
}
