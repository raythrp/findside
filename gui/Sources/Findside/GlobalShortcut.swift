import AppKit
import Foundation

/// Process-global **⇧⌘Space** shortcut. Both in-app and OS-global delivery
/// are installed. OS-global delivery requires macOS keyboard-monitoring /
/// Accessibility permission; in-app delivery always works and uses the same
/// `Focus Search` action. Findside never requests permission itself.
final class GlobalShortcutController {
    static let shared = GlobalShortcutController()
    static let keyCode: UInt16 = 49 // Space
    static let requiredModifiers: NSEvent.ModifierFlags = [.command, .shift]

    private var localMonitor: Any?
    private var globalMonitor: Any?
    private var trigger: (() -> Void)?

    func start(trigger: @escaping () -> Void) {
        stop()
        self.trigger = trigger

        localMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            guard Self.matches(event) else { return event }
            trigger()
            return nil // Consume in-app shortcut; don't also run another command.
        }

        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { event in
            guard Self.matches(event), !NSApplication.shared.isActive else { return }
            trigger()
        }
    }

    func stop() {
        if let localMonitor { NSEvent.removeMonitor(localMonitor) }
        if let globalMonitor { NSEvent.removeMonitor(globalMonitor) }
        localMonitor = nil
        globalMonitor = nil
        trigger = nil
    }

    static func matches(_ event: NSEvent) -> Bool {
        matches(keyCode: event.keyCode, modifierFlags: event.modifierFlags)
    }

    static func matches(keyCode: UInt16, modifierFlags: NSEvent.ModifierFlags) -> Bool {
        let modifiers = modifierFlags.intersection(.deviceIndependentFlagsMask)
        return keyCode == Self.keyCode
            && modifiers.contains(.command)
            && modifiers.contains(.shift)
            && !modifiers.contains(.option)
            && !modifiers.contains(.control)
            && !modifiers.contains(.function)
    }
}
