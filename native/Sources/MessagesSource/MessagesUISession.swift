import Foundation
import AppKit
import ApplicationServices
import SourceSupport

public enum MessagesUIInput: Sendable, Equatable {
    case click(CGPoint), controlClick(CGPoint, dismissFirst: Bool), keys([Int], command: Bool)
    var script: String {
        switch self {
        case .click(let point): MessagesUIScript.click(point)
        case .controlClick(let point, let dismiss): MessagesUIScript.controlClick(point, dismissFirst: dismiss)
        case .keys(let codes, let command): MessagesUIScript.keys(codes, command: command)
        }
    }
}

public protocol MessagesUIDriver: Sendable {
    func frontmostProcess() -> pid_t?
    func messagesProcess() -> pid_t?
    func activateMessages()
    func systemEvents(_ script: String) -> Int
    func input(_ input: MessagesUIInput) -> Int
}

extension MessagesUIDriver {
    public func input(_ input: MessagesUIInput) -> Int { systemEvents(input.script) }
}

public struct LiveMessagesUIDriver: MessagesUIDriver {
    public init() {}
    public func frontmostProcess() -> pid_t? { NSWorkspace.shared.frontmostApplication?.processIdentifier }
    public func messagesProcess() -> pid_t? { MessagesNavigation.application?.processIdentifier }
    public func activateMessages() {
        if let application = MessagesNavigation.application { _ = application.activate() }
        else if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.MobileSMS") {
            NSWorkspace.shared.openApplication(at: url, configuration: NSWorkspace.OpenConfiguration(), completionHandler: nil)
        }
    }
    public func systemEvents(_ script: String) -> Int { MessagesAppleScript.execute(script) }
    public func input(_ input: MessagesUIInput) -> Int {
        guard AXIsProcessTrusted(), let pid = messagesProcess(), frontmostProcess() == pid,
              let source = CGEventSource(stateID: .privateState) else { return -1 }
        func key(_ code: Int, command: Bool = false) -> Bool {
            guard frontmostProcess() == pid, let key = CGKeyCode(exactly: code),
                  let down = CGEvent(keyboardEventSource: source, virtualKey: key, keyDown: true),
                  let up = CGEvent(keyboardEventSource: source, virtualKey: key, keyDown: false) else { return false }
            down.flags = command ? .maskCommand : []
            up.flags = command ? .maskCommand : []
            down.postToPid(pid)
            up.postToPid(pid)
            Thread.sleep(forTimeInterval: 0.03)
            return true
        }
        func click(_ point: CGPoint, control: Bool) -> Bool {
            guard frontmostProcess() == pid,
                  let down = CGEvent(mouseEventSource: source, mouseType: .leftMouseDown, mouseCursorPosition: point, mouseButton: .left),
                  let up = CGEvent(mouseEventSource: source, mouseType: .leftMouseUp, mouseCursorPosition: point, mouseButton: .left) else { return false }
            down.flags = control ? .maskControl : []
            up.flags = control ? .maskControl : []
            down.postToPid(pid)
            up.postToPid(pid)
            Thread.sleep(forTimeInterval: 0.05)
            return true
        }
        let passed: Bool
        switch input {
        case .click(let point): passed = click(point, control: false)
        case .controlClick(let point, let dismiss): passed = (!dismiss || key(MessagesUISession.escape)) && click(point, control: true)
        case .keys(let codes, let command): passed = codes.allSatisfy { key($0, command: command) }
        }
        return passed ? 0 : -1
    }
}

public enum MessagesUIScript {
    static func process(_ lines: [String]) -> String { (["tell application \"System Events\"", "tell process \"Messages\""] + lines + ["end tell", "end tell"]).joined(separator: "\n") }
    static func point(_ point: CGPoint) -> String { "{" + String(Int(point.x)) + "," + String(Int(point.y)) + "}" }
    public static func click(_ at: CGPoint) -> String { process(["set frontmost to true", "key up control", "click at " + point(at)]) }
    public static func controlClick(_ at: CGPoint, dismissFirst: Bool) -> String { process(["set frontmost to true"] + (dismissFirst ? ["key code 53"] : []) + ["key down control", "try", "click at " + point(at), "on error", "key up control", "error number -1", "end try", "key up control"]) }
    public static func keys(_ codes: [Int], command: Bool = false) -> String { process(["key up control"] + codes.map { "key code " + String($0) + (command ? " using {command down}" : "") }) }
}

@UIActor
public struct MessagesUISession {
    public nonisolated static let enter = 36
    public nonisolated static let escape = 53
    public let pid: pid_t
    public let root: AXUIElement
    let driver: any MessagesUIDriver
    public init(pid: pid_t, driver: any MessagesUIDriver) {
        self.pid = pid
        self.driver = driver
        root = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(root, 1)
    }
    public static func frontmost(_ driver: any MessagesUIDriver = LiveMessagesUIDriver(), trusted: Bool = AXIsProcessTrusted()) throws -> MessagesUISession {
        guard trusted, let pid = driver.messagesProcess(), driver.frontmostProcess() == pid else { throw SourceFailure.conflict }
        return MessagesUISession(pid: pid, driver: driver)
    }
    public static func activate(_ driver: any MessagesUIDriver = LiveMessagesUIDriver(), settle: TimeInterval = 0.2) {
        driver.activateMessages()
        RunLoop.current.run(until: Date().addingTimeInterval(settle))
        let deadline = Date().addingTimeInterval(3)
        repeat {
            if let messages = driver.messagesProcess(), driver.frontmostProcess() == messages { return }
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        } while Date() < deadline
    }
    public func fence() throws { guard driver.frontmostProcess() == pid else { throw SourceFailure.conflict } }
    public func run(_ script: String) throws {
        try fence()
        guard driver.systemEvents(script) == 0 else { throw SourceFailure.conflict }
    }
    private func input(_ input: MessagesUIInput) throws {
        try fence()
        guard driver.input(input) == 0 else { throw SourceFailure.conflict }
    }
    public func click(at point: CGPoint) throws { try input(.click(point)) }
    public func controlClick(at point: CGPoint, dismissFirst: Bool = true) throws { try input(.controlClick(point, dismissFirst: dismissFirst)) }
    public func press(_ code: Int, command: Bool = false) throws { try input(.keys([code], command: command)) }
    public func focused(_ element: AXUIElement) -> Bool {
        var focused: CFTypeRef?
        guard AXUIElementCopyAttributeValue(root, kAXFocusedUIElementAttribute as CFString, &focused) == .success, let focused else { return false }
        return CFEqual(focused, element)
    }
    public func focus(_ element: AXUIElement, failure: any Error) throws {
        try fence()
        guard AXUIElementSetAttributeValue(element, kAXFocusedAttribute as CFString, kCFBooleanTrue) == .success, focused(element) else { throw failure }
    }
    public func enter(_ text: String, into element: AXUIElement) throws {
        try focus(element, failure: MessagesUIFailure.composerUnavailable)
        let valueAttribute = kAXValueAttribute as CFString
        var settable = DarwinBoolean(false)
        if AXUIElementIsAttributeSettable(element, valueAttribute, &settable) == .success, settable.boolValue {
            try fence()
            guard focused(element), AXUIElementSetAttributeValue(element, valueAttribute, text as CFString) == .success else { throw SourceFailure.conflict }
            return
        }

        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, valueAttribute, &value) == .success,
              let current = value as? String else { throw SourceFailure.conflict }
        var range = CFRange(location: 0, length: current.utf16.count)
        try fence()
        guard focused(element), let selection = AXValueCreate(.cfRange, &range),
              AXUIElementSetAttributeValue(element, kAXSelectedTextRangeAttribute as CFString, selection) == .success else { throw SourceFailure.conflict }
        try fence()
        guard focused(element),
              AXUIElementSetAttributeValue(element, kAXSelectedTextAttribute as CFString, text as CFString) == .success else { throw SourceFailure.conflict }
    }
    public func erase(_ element: AXUIElement) throws {
        try enter("", into: element)
    }
}
