import AppKit
import QuickLook
import QuickLookUI
import SwiftUI

/// Finder-style Quick Look via the shared native QLPreviewPanel.
final class QuickLookPresenter: NSObject, QLPreviewPanelDataSource, QLPreviewPanelDelegate {
    static let shared = QuickLookPresenter()

    private var items: [NSURL] = []
    /// Where keyboard + selection should return when preview closes.
    private weak var sourceWindow: NSWindow?
    private weak var sourceResponder: NSResponder?
    /// Keep the responder inserted at the end of the window's responder chain;
    /// QLPreviewPanel asks the chain for a QLPreviewPanelController before it
    /// will show.
    private var controllers: [ObjectIdentifier: PreviewPanelResponder] = [:]

    var isVisible: Bool {
        QLPreviewPanel.shared()?.isVisible ?? false
    }

    func toggle(urls: [URL], index: Int) {
        if isVisible {
            hide()
        } else {
            present(urls: urls, index: index)
        }
    }

    /// `present` is idempotent. Repeated force-press events update the current
    /// preview instead of accidentally toggling it closed.
    func present(urls: [URL], index: Int) {
        guard !urls.isEmpty else { return }
        items = urls.map { $0 as NSURL }

        let wasVisible = isVisible
        if !wasVisible {
            let source = NSApp?.keyWindow ?? NSApp?.mainWindow
            sourceWindow = source
            sourceResponder = source?.firstResponder
            if let source {
                installController(for: source)
            }
        }

        guard let panel = QLPreviewPanel.shared() else { return }
        panel.dataSource = self
        panel.delegate = self
        panel.currentPreviewItemIndex = min(max(0, index), items.count - 1)
        panel.reloadData()

        NSApp?.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
        panel.updateController()
    }

    func hide() {
        guard let panel = QLPreviewPanel.shared() else { return }
        panel.orderOut(nil)
        restoreSourceFocus()
    }

    private func restoreSourceFocus() {
        let window = sourceWindow
        let responder = sourceResponder
        sourceWindow = nil
        sourceResponder = nil

        // Never pull the user back into Findside after they switched apps.
        guard NSApp?.isActive == true, let window else { return }
        window.makeKey()
        if let responder {
            window.makeFirstResponder(responder)
        }
    }

    private func installController(for window: NSWindow) {
        let key = ObjectIdentifier(window)
        if controllers[key] != nil { return }

        let responder = PreviewPanelResponder()
        responder.nextResponder = window.nextResponder
        window.nextResponder = responder
        controllers[key] = responder
    }

    // MARK: QLPreviewPanelDataSource

    func numberOfPreviewItems(in panel: QLPreviewPanel) -> Int {
        items.count
    }

    func previewPanel(_ panel: QLPreviewPanel, previewItemAt index: Int) -> QLPreviewItem {
        items[index]
    }
}

extension QuickLookPresenter {
    func windowDidClose(_ notification: Notification) {
        restoreSourceFocus()
    }
}

/// QLPreviewPanel only appears when it finds this protocol in the responder
/// chain. The SwiftUI window has no controller of its own, so we splice one in.
final class PreviewPanelResponder: NSResponder {
    override func acceptsPreviewPanelControl(_ panel: QLPreviewPanel!) -> Bool {
        true
    }

    override func beginPreviewPanelControl(_ panel: QLPreviewPanel!) {
        panel.dataSource = QuickLookPresenter.shared
    }

    override func endPreviewPanelControl(_ panel: QLPreviewPanel!) {
        panel.dataSource = nil
    }
}
