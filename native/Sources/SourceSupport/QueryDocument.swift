import Foundation
import Darwin

public func queryDocument(_ args: JSON) throws -> Data {
    let encoded = args["data_base64"].string
    let path = args["file"].string
    guard encoded.isEmpty != path.isEmpty else { throw SourceFailure.invalid }
    if !encoded.isEmpty {
        guard let data = Data(base64Encoded: encoded), !data.isEmpty else { throw SourceFault(.invalid, "document_empty") }
        guard data.count <= 8 << 20 else { throw SourceFault(.invalid, "document_too_large") }
        return data
    }
    guard path.hasPrefix("/") else { throw SourceFailure.invalid }
    let descriptor = open(path, O_RDONLY | O_NONBLOCK)
    guard descriptor >= 0 else { throw SourceFault(.unavailable, frameworkReason(NSError(domain: NSPOSIXErrorDomain, code: Int(errno)))) }
    let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
    var info = stat()
    guard fstat(descriptor, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
          info.st_size > 0, info.st_size <= 8 << 20 else {
        try? handle.close()
        throw SourceFault(.invalid, info.st_size > 8 << 20 ? "document_too_large" : "document_empty")
    }
    defer { try? handle.close() }
    guard let data = try handle.read(upToCount: (8 << 20) + 1), !data.isEmpty else { throw SourceFault(.invalid, "document_empty") }
    guard data.count <= 8 << 20 else { throw SourceFault(.invalid, "document_too_large") }
    return data
}
