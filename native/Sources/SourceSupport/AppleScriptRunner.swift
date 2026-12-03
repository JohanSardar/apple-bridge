import Foundation
import AppKit
import Carbon
import OSAKit
import os

private final class PermissionReply: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<Int32, Never>?
    init(_ continuation: CheckedContinuation<Int32, Never>) { self.continuation = continuation }
    var pending: Bool { lock.withLock { continuation != nil } }
    func finish(_ status: Int32) {
        let reply = lock.withLock {
            let reply = continuation
            continuation = nil
            return reply
        }
        reply?.resume(returning: status)
    }
}

public enum AppleScriptRunner {
    private static let permissionQueue = DispatchQueue(label: "apple-bridge.automation-permission")
    private static let scriptQueue = DispatchQueue(label: "apple-bridge.apple-script", qos: .userInitiated)
    private static let timedOut: Int32 = -1712

    public static func automationStatus(after interval: TimeInterval = 10, check: @escaping @Sendable () -> Int32) async -> Int32 {
        await withCheckedContinuation { continuation in
            let reply = PermissionReply(continuation)
            permissionQueue.async {
                guard reply.pending else { return }
                reply.finish(check())
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + interval) { reply.finish(timedOut) }
        }
    }

    public static func automationStatus(target bundle: String) async -> Int32 {
        await automationStatus {
            let target = NSAppleEventDescriptor(bundleIdentifier: bundle)
            return AEDeterminePermissionToAutomateTarget(target.aeDesc, AEEventClass(kAECoreSuite), AEEventID(kAEGetData), false)
        }
    }

    @MainActor
    public static func launch(_ bundle: String) async -> Bool {
        guard NSRunningApplication.runningApplications(withBundleIdentifier: bundle).isEmpty else { return true }
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundle) else { return false }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = false
        return (try? await NSWorkspace.shared.openApplication(at: url, configuration: configuration)) != nil
    }

    @MainActor
    public static func run(_ source: String, target bundle: String? = nil) async throws -> JSON {
        try Task.checkCancellation()
        if let bundle {
            guard await launch(bundle) else { return failed(-600) }
            let status = await automationStatus(target: bundle)
            guard status == noErr else { return failed(Int(status)) }
        }
        return try await execute(source)
    }

    public static func execute(_ source: String) async throws -> JSON {
        try Task.checkCancellation()
        let cancelled = OSAllocatedUnfairLock(initialState: false)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                scriptQueue.async {
                    guard !cancelled.withLock({ $0 }) else {
                        continuation.resume(throwing: CancellationError())
                        return
                    }
                    continuation.resume(with: Result { try executeSynchronously(source) })
                }
            }
        } onCancel: {
            cancelled.withLock { $0 = true }
        }
    }

    private static func executeSynchronously(_ source: String) throws -> JSON {
        try autoreleasepool {
            guard let language = OSALanguage(forName: "AppleScript") else { throw SourceFailure.unavailable }
            let instance = OSALanguageInstance(language: language)
            let status = OSASetActiveProc(instance.componentInstance, { _ in OSErr(noErr) }, nil)
            guard status == noErr else { return failed(Int(status)) }
            let script = OSAScript(source: source, from: nil, languageInstance: instance, using: [])
            var error: NSDictionary?
            let result = script.executeAndReturnError(&error)
            if let error { return failed(error[OSAScriptErrorNumberKey] as? Int ?? 0) }
            return .object(["result": .string(result?.stringValue ?? "")])
        }
    }

    private static func failed(_ number: Int) -> JSON {
        .object(["error_number": .number(Double(number))])
    }
}
