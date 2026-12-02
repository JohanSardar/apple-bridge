import Foundation
@preconcurrency import Photos
import SourceSupport

func photosFault(_ error: any Error) -> SourceFault {
    if let fault = error as? SourceFault { return fault }
    if let plain = error as? SourceFailure { return SourceFault(plain, "") }
    if error is CancellationError { return SourceFault(.unavailable, "interrupted") }
    let value = error as NSError
    let candidates = [value] + [value.userInfo[NSUnderlyingErrorKey] as? NSError].compactMap { $0 }
    for candidate in candidates where candidate.domain == PHPhotosErrorDomain {
        switch PHPhotosError.Code(rawValue: candidate.code) {
        case .networkAccessRequired: return SourceFault(.unavailable, "icloud_network_required")
        case .networkError: return SourceFault(.unavailable, "icloud_network:" + frameworkError(candidate))
        case .notEnoughSpace: return SourceFault(.unavailable, "disk_full")
        case .missingResource, .invalidResource: return SourceFault(.unavailable, "resource_missing")
        case .accessUserDenied, .accessRestricted: return SourceFault(.permissionMissing, "permission_denied")
        case .libraryVolumeOffline: return SourceFault(.unavailable, "library_offline")
        case .relinquishingLibraryBundleToWriter, .switchingSystemPhotoLibrary: return SourceFault(.unavailable, "library_busy")
        case .identifierNotFound: return SourceFault(.unavailable, "asset_missing")
        case .userCancelled, .operationInterrupted: return SourceFault(.unavailable, "interrupted")
        case .requestNotSupportedForAsset: return SourceFault(.unsupported, "resource_unsupported")
        default: return SourceFault(.unavailable, frameworkReason(value))
        }
    }
    return SourceFault.from(error)
}
