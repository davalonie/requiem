import SwiftUI
import UIKit
import WebKit

struct RequiemWebView: UIViewRepresentable {
    let serverURL: URL
    let reloadID: Int
    @Binding var isLoading: Bool
    @Binding var loadError: String?

    func makeCoordinator() -> Coordinator {
        Coordinator(isLoading: $isLoading, loadError: $loadError)
    }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.allowsInlineMediaPlayback = true
        configuration.ignoresViewportScaleLimits = false

        let viewportLock = WKUserScript(
            source: """
            const viewport = document.querySelector('meta[name="viewport"]') || document.head.appendChild(document.createElement('meta'));
            viewport.name = 'viewport';
            const settings = viewport.content.split(',').map(value => value.trim()).filter(value => !/^(maximum-scale|user-scalable)\\s*=/i.test(value));
            settings.push('maximum-scale=1', 'user-scalable=no');
            viewport.content = settings.join(', ');
            """,
            injectionTime: .atDocumentEnd,
            forMainFrameOnly: true
        )
        configuration.userContentController.addUserScript(viewportLock)

        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
        webView.allowsBackForwardNavigationGestures = true
        webView.scrollView.pinchGestureRecognizer?.isEnabled = false
        webView.isOpaque = false
        webView.backgroundColor = UIColor(RequiemTheme.background)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        let coordinator = context.coordinator
        guard coordinator.loadedURL != serverURL || coordinator.reloadID != reloadID else {
            return
        }

        coordinator.loadedURL = serverURL
        coordinator.reloadID = reloadID
        webView.load(URLRequest(
            url: serverURL,
            cachePolicy: .reloadIgnoringLocalCacheData,
            timeoutInterval: 30
        ))
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate {
        @Binding private var isLoading: Bool
        @Binding private var loadError: String?
        var loadedURL: URL?
        var reloadID = 0

        init(isLoading: Binding<Bool>, loadError: Binding<String?>) {
            _isLoading = isLoading
            _loadError = loadError
        }

        func webView(
            _ webView: WKWebView,
            didStartProvisionalNavigation navigation: WKNavigation!
        ) {
            isLoading = true
            loadError = nil
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            isLoading = false
            loadError = nil
        }

        func webView(
            _ webView: WKWebView,
            didFailProvisionalNavigation navigation: WKNavigation!,
            withError error: Error
        ) {
            finish(with: error)
        }

        func webView(
            _ webView: WKWebView,
            didFail navigation: WKNavigation!,
            withError error: Error
        ) {
            finish(with: error)
        }

        private func finish(with error: Error) {
            guard (error as NSError).code != NSURLErrorCancelled else {
                return
            }
            isLoading = false
            loadError = error.localizedDescription
        }
    }
}
