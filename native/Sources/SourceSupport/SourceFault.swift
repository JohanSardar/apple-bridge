import Foundation

public struct SourceFault: Error, Equatable, Sendable {
    public let failure: SourceFailure
    public let reason: String

    public init(_ failure: SourceFailure, _ reason: String) {
        self.failure = failure
        self.reason = reason
    }

    public static func from(_ error: any Error, default failure: SourceFailure = .unavailable) -> SourceFault {
        if let fault = error as? SourceFault { return fault }
        if let plain = error as? SourceFailure { return SourceFault(plain, "") }
        return SourceFault(failure, frameworkReason(error))
    }
}

public func frameworkError(_ error: any Error) -> String {
    let value = error as NSError
    let domain = String(value.domain.filter { $0.isASCII && ($0.isLetter || $0.isNumber || "._-".contains($0)) }.prefix(80))
    return "\(domain.isEmpty ? "unknown" : domain):\(value.code)"
}

public func frameworkReason(_ error: any Error) -> String {
    let value = error as NSError
    if let known = knownReason(value) { return known }
    if let underlying = value.userInfo[NSUnderlyingErrorKey] as? NSError, let known = knownReason(underlying) { return known }
    if value.domain.hasPrefix("CloudPhotoLibrary") || value.domain.hasPrefix("com.apple.photos.error") || value.domain.contains("CloudKit") {
        return "icloud_failed:" + frameworkError(value)
    }
    if let underlying = value.userInfo[NSUnderlyingErrorKey] as? NSError,
       underlying.domain.hasPrefix("CloudPhotoLibrary") || underlying.domain.contains("CloudKit") {
        return "icloud_failed:" + frameworkError(underlying)
    }
    return "framework:" + frameworkError(value)
}

private func knownReason(_ value: NSError) -> String? {
    switch value.domain {
    case NSCocoaErrorDomain:
        switch value.code {
        case NSFileWriteOutOfSpaceError: return "disk_full"
        case NSFileReadNoPermissionError, NSFileWriteNoPermissionError: return "file_permission:" + frameworkError(value)
        case NSFileReadNoSuchFileError, NSFileNoSuchFileError: return "file_missing:" + frameworkError(value)
        default: return nil
        }
    case NSPOSIXErrorDomain:
        switch Int32(truncatingIfNeeded: value.code) {
        case ENOSPC, EDQUOT: return "disk_full"
        case EACCES, EPERM: return "file_permission:" + frameworkError(value)
        case ENOENT: return "file_missing:" + frameworkError(value)
        default: return nil
        }
    case NSURLErrorDomain:
        return "network:" + frameworkError(value)
    case "CNErrorDomain" where value.code == 100:
        return "permission_denied"
    case "MKErrorDomain":
        switch value.code {
        case 2: return "service_failed:" + frameworkError(value)
        case 3: return "throttled"
        case 4: return "no_results"
        case 5: return "no_route"
        default: return nil
        }
    default:
        return nil
    }
}
