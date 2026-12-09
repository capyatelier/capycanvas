import Foundation
import Darwin

enum WorkspacePackageKind: String, CaseIterable {
    case workspaceBackup = "workspace_backup", toolbar
    var fileExtension: String {
        switch self { case .workspaceBackup: "capyworkspace"; case .toolbar: "capytoolbar" }
    }
    static func forURL(_ url: URL) -> Self? { allCases.first { $0.fileExtension == url.pathExtension.lowercased() } }
}

enum WorkspacePackageFiles {
    private static let io = DispatchQueue(label: "art.capycanvas.workspace-packages", qos: .userInitiated)
    static func openDescriptor(from url: URL) async throws -> Int32 {
        try await withCheckedThrowingContinuation { continuation in
            io.async {
                do {
                    let fd: Int32 = try ProjectFileIO.coordinate(url, writing: false) { source in
                        let file = try FileHandle(forReadingFrom: source)
                        defer { try? file.close() }
                        let duplicated = Darwin.dup(file.fileDescriptor)
                        guard duplicated >= 0 else {
                            throw HostFailure(message: "Could not open the workspace package")
                        }
                        return duplicated
                    }
                    continuation.resume(returning: fd)
                } catch { continuation.resume(throwing: error) }
            }
        }
    }
}
