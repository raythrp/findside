import AppKit
import QuickLook
import QuickLookUI
import SwiftUI

/// Finder-style Quick Look via the shared native QLPreviewPanel.
final class QuickLookPresenter: NSObject, QLPreviewPanelDataSource {
    static let shared = QuickLookPresenter()

    private var items: [NSURL] = []
    /// Keep the responder inserted at the end of the window's responder chain;
    /// QLPreviewPanel asks the chain for a QLPreviewPanelController before it
    /// will show.
    private var controllers: [ObjectIdentifier: PreviewPanelResponder] = [:]

    var isVisible: Bool {
        QLPreviewPanel.shared()?.isVisible ?? false
    }

    func toggle(urls: [URL], index: Int) {
        if isVisible {
            QLPreviewPanel.shared()?.orderOut(nil)
        } else {
            present(urls: urls, index: index)
        }
    }

    func present(urls: [URL], index: Int) {
        guard !urls.isEmpty else { return }
        items = urls.map { $0 as NSURL }

        if let window = NSApp?.keyWindow ?? NSApp?.mainWindow {
            installController(for: window)
        }

        guard let panel = QLPreviewPanel.shared() else { return }
        panel.dataSource = self
        panel.currentPreviewItemIndex = min(max(0, index), items.count - 1)
        panel.reloadData()

        NSApp?.activate(ignoringOtherApps: true)
        panel.makeKeyAndOrderFront(nil)
        panel.updateController()
    }

    func hide() {
        QLPreviewPanel.shared()?.orderOut(nil)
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
