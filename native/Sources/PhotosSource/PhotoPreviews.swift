import Foundation
import AppKit
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers
@preconcurrency import Photos
import SourceSupport

let photoImageByteLimit = 172 << 10
let photoResultByteLimit = 250_000

func fitsNativeFrame(_ result: JSON) throws -> JSON {
    guard try JSONEncoder().encode(result).count <= photoResultByteLimit else { throw SourceFailure.unavailable }
    return result
}

@concurrent
func photoPreview(_ args: JSON) async throws -> JSON {
    try fields(args, ["asset_id", "max_px", "network_access", "include_hidden"])
    let size = try integer(args, "max_px", default: 512, maximum: 1536, minimum: 64)
    let network = try boolean(args, "network_access", default: true)
    let photo = try visibleAsset(string(args, "asset_id"), includeHidden: boolean(args, "include_hidden", default: false))
    let image = try await renderedImage(photo, longestSide: size, network: network)
    let canvas = try drawingContext(width: image.width, height: image.height)
    canvas.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
    guard let flattened = canvas.makeImage() else { throw SourceFailure.unavailable }
    var result = try encodedImage(flattened).object
    result["asset_id"] = .string(photo.localIdentifier)
    result["type"] = .string(mediaTypeName(photo))
    result["created_at"] = photo.creationDate.map { .string(timestamp($0)) } ?? .null
    result["original_width"] = .number(Double(photo.pixelWidth))
    result["original_height"] = .number(Double(photo.pixelHeight))
    return try fitsNativeFrame(.object(result))
}

@concurrent
func photoContactSheet(_ args: JSON) async throws -> JSON {
    try fields(args, ["asset_ids", "columns", "cell_px", "network_access", "include_hidden"])
    guard case .array(let ids) = args["asset_ids"], !ids.isEmpty, ids.count <= 30 else { throw SourceFailure.invalid }
    let network = try boolean(args, "network_access", default: false)
    let hidden = try boolean(args, "include_hidden", default: false)
    let photos = try ids.map { value -> PHAsset in
        guard case .string(let id) = value else { throw SourceFailure.invalid }
        return try visibleAsset(id, includeHidden: hidden)
    }
    guard Set(photos.map(\.localIdentifier)).count == photos.count else { throw SourceFailure.invalid }
    let columns = try integer(args, "columns", default: min(photos.count, 5), maximum: 8, minimum: 1)
    let cell = try integer(args, "cell_px", default: 256, maximum: 384, minimum: 96)
    let rows = (photos.count + columns - 1) / columns
    let gap = 4
    let width = columns * cell + (columns + 1) * gap
    let height = rows * cell + (rows + 1) * gap
    let canvas = try drawingContext(width: width, height: height)
    canvas.setFillColor(CGColor(gray: 0.12, alpha: 1))
    canvas.fill(CGRect(x: 0, y: 0, width: width, height: height))
    var cells = [JSON](repeating: .null, count: photos.count)
    try await withThrowingTaskGroup(of: (Int, CGImage?).self) { group in
        func submit(_ index: Int) {
            let photo = photos[index]
            group.addTask {
                do {
                    return (index, try await renderedImage(photo, longestSide: cell, network: network))
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    return (index, nil)
                }
            }
        }
        let parallelism = min(4, photos.count)
        for index in 0..<parallelism { submit(index) }
        var next = parallelism
        while let (index, image) = try await group.next() {
            try Task.checkCancellation()
            if next < photos.count {
                submit(next)
                next += 1
            }
            let photo = photos[index]
            let column = index % columns
            let row = index / columns
            let frame = CGRect(x: gap + column * (cell + gap), y: height - (row + 1) * (cell + gap), width: cell, height: cell)
            if let image {
                let scale = min(Double(cell) / Double(image.width), Double(cell) / Double(image.height), 1)
                let drawn = CGSize(width: Double(image.width) * scale, height: Double(image.height) * scale)
                canvas.draw(image, in: CGRect(x: frame.midX - drawn.width / 2, y: frame.midY - drawn.height / 2, width: drawn.width, height: drawn.height))
            } else {
                canvas.setFillColor(CGColor(gray: 0.25, alpha: 1))
                canvas.fill(frame)
            }
            drawLabel(String(index + 1), in: canvas, at: frame, cell: cell)
            cells[index] = .object(["number": .number(Double(index + 1)), "asset_id": .string(photo.localIdentifier), "type": .string(mediaTypeName(photo)), "created_at": photo.creationDate.map { .string(timestamp($0)) } ?? .null, "rendered": .bool(image != nil)])
        }
    }
    guard let sheet = canvas.makeImage() else { throw SourceFailure.unavailable }
    var result = try encodedImage(sheet).object
    result["cells"] = .array(cells)
    result["columns"] = .number(Double(columns))
    return try fitsNativeFrame(.object(result))
}

private func visibleAsset(_ id: String, includeHidden: Bool) throws -> PHAsset {
    let photo = try asset(id)
    guard includeHidden || !photo.isHidden else { throw SourceFailure.invalid }
    guard photo.mediaType == .image || photo.mediaType == .video else { throw SourceFailure.unsupported }
    return photo
}

private func mediaTypeName(_ photo: PHAsset) -> String {
    [PHAssetMediaType.image: "image", .video: "video", .audio: "audio"][photo.mediaType] ?? "unknown"
}

final class ImageRequest: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<CGImage, Error>?
    private var id: PHImageRequestID?
    private var cancelled = false
    private var finished = false

    func begin(_ continuation: CheckedContinuation<CGImage, Error>) -> Bool {
        lock.lock()
        if cancelled {
            finished = true
            lock.unlock()
            continuation.resume(throwing: CancellationError())
            return false
        }
        self.continuation = continuation
        lock.unlock()
        return true
    }

    func started(_ request: PHImageRequestID) {
        lock.lock()
        id = request
        let cancel = cancelled
        lock.unlock()
        if cancel { PHImageManager.default().cancelImageRequest(request) }
    }

    func finish(_ result: Result<CGImage, Error>) {
        lock.lock()
        let waiting = continuation
        continuation = nil
        finished = true
        lock.unlock()
        waiting?.resume(with: result)
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let waiting = continuation
        continuation = nil
        let request = id
        lock.unlock()
        waiting?.resume(throwing: CancellationError())
        if let request { PHImageManager.default().cancelImageRequest(request) }
    }
}

func displayJPEG(_ photo: PHAsset, network: Bool, limit: Int) async throws -> Data {
    let full = try await requestedImage(photo, target: PHImageManagerMaximumSize, resize: .none, network: network)
    let longest = max(full.width, full.height)
    var image = longest > 8000 ? try scaled(full, by: 8000 / Double(longest)) : full
    while true {
        for quality in [0.92, 0.85, 0.75, 0.65] {
            try Task.checkCancellation()
            let data = NSMutableData()
            guard let destination = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil) else { throw SourceFailure.unavailable }
            CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: quality, kCGImagePropertyOrientation: 1] as CFDictionary)
            guard CGImageDestinationFinalize(destination) else { throw SourceFailure.unavailable }
            if data.length <= limit { return data as Data }
        }
        guard max(image.width, image.height) > 512 else { throw SourceFault(.unavailable, "display_too_large") }
        image = try scaled(image, by: 0.8)
    }
}

private func renderedImage(_ photo: PHAsset, longestSide: Int, network: Bool) async throws -> CGImage {
    let image = try await requestedImage(photo, target: CGSize(width: longestSide, height: longestSide), resize: .exact, network: network)
    let scale = min(Double(longestSide) / Double(max(image.width, image.height)), 1)
    if scale >= 1 { return image }
    let width = max(1, Int((Double(image.width) * scale).rounded()))
    let height = max(1, Int((Double(image.height) * scale).rounded()))
    let canvas = try drawingContext(width: width, height: height)
    canvas.interpolationQuality = .high
    canvas.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    guard let resized = canvas.makeImage() else { throw SourceFailure.unavailable }
    return resized
}

private func requestedImage(_ photo: PHAsset, target: CGSize, resize: PHImageRequestOptionsResizeMode, network: Bool) async throws -> CGImage {
    let options = PHImageRequestOptions()
    options.deliveryMode = .highQualityFormat
    options.resizeMode = resize
    options.isNetworkAccessAllowed = network
    options.isSynchronous = false
    options.version = .current
    let request = ImageRequest()
    let image: CGImage = try await withTaskCancellationHandler {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<CGImage, Error>) in
            guard request.begin(continuation) else { return }
            let id = PHImageManager.default().requestImage(for: photo, targetSize: target, contentMode: .aspectFit, options: options) { result, info in
                if (info?[PHImageResultIsDegradedKey] as? Bool) == true { return }
                if (info?[PHImageCancelledKey] as? Bool) == true {
                    request.finish(.failure(CancellationError()))
                } else if let result, let cgImage = largestImage(result) {
                    request.finish(.success(cgImage))
                } else if let error = info?[PHImageErrorKey] as? Error {
                    request.finish(.failure(photosFault(error)))
                } else if !network, (info?[PHImageResultIsInCloudKey] as? Bool) == true {
                    request.finish(.failure(SourceFault(.unavailable, "icloud_network_required")))
                } else {
                    request.finish(.failure(SourceFault(.unavailable, "image_unavailable")))
                }
            }
            request.started(id)
        }
    } onCancel: {
        request.cancel()
    }
    try Task.checkCancellation()
    return image
}

private func largestImage(_ image: NSImage) -> CGImage? {
    let bitmaps = image.representations.compactMap { ($0 as? NSBitmapImageRep)?.cgImage }
    return bitmaps.max { $0.width * $0.height < $1.width * $1.height } ?? image.cgImage(forProposedRect: nil, context: nil, hints: nil)
}

private func drawingContext(width: Int, height: Int) throws -> CGContext {
    guard width > 0, height > 0, let space = CGColorSpace(name: CGColorSpace.sRGB),
          let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { throw SourceFailure.unavailable }
    context.setFillColor(CGColor(gray: 1, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: width, height: height))
    return context
}

private func drawLabel(_ text: String, in context: CGContext, at frame: CGRect, cell: Int) {
    let size = max(14, Double(cell) / 9)
    let font = CTFontCreateWithName("Helvetica-Bold" as CFString, size, nil)
    let attributes: [NSAttributedString.Key: Any] = [NSAttributedString.Key(kCTFontAttributeName as String): font, NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(gray: 1, alpha: 1)]
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
    let bounds = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
    let padding = size / 3
    let box = CGRect(x: frame.minX + 4, y: frame.maxY - 4 - bounds.height - 2 * padding, width: bounds.width + 2 * padding, height: bounds.height + 2 * padding)
    context.setFillColor(CGColor(gray: 0, alpha: 0.72))
    context.addPath(CGPath(roundedRect: box, cornerWidth: padding, cornerHeight: padding, transform: nil))
    context.fillPath()
    context.textPosition = CGPoint(x: box.minX + padding - bounds.minX, y: box.minY + padding - bounds.minY)
    CTLineDraw(line, context)
}

private func encodedImage(_ image: CGImage) throws -> JSON {
    for scale in [1.0, 0.8, 0.64, 0.5, 0.4] {
        let candidate = try scaled(image, by: scale)
        for quality in [0.82, 0.7, 0.55, 0.42] {
            let data = NSMutableData()
            guard let destination = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil) else { throw SourceFailure.unavailable }
            CGImageDestinationAddImage(destination, candidate, [kCGImageDestinationLossyCompressionQuality: quality, kCGImagePropertyOrientation: 1] as CFDictionary)
            guard CGImageDestinationFinalize(destination) else { throw SourceFailure.unavailable }
            if data.length <= photoImageByteLimit {
                return .object(["mime_type": .string("image/jpeg"), "width": .number(Double(candidate.width)), "height": .number(Double(candidate.height)), "bytes": .number(Double(data.length)), "image_base64": .string((data as Data).base64EncodedString())])
            }
        }
    }
    throw SourceFailure.unavailable
}

private func scaled(_ image: CGImage, by scale: Double) throws -> CGImage {
    guard scale < 1 else { return image }
    let width = max(1, Int((Double(image.width) * scale).rounded()))
    let height = max(1, Int((Double(image.height) * scale).rounded()))
    let canvas = try drawingContext(width: width, height: height)
    canvas.interpolationQuality = .high
    canvas.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    guard let result = canvas.makeImage() else { throw SourceFailure.unavailable }
    return result
}
