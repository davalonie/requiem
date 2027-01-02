import Foundation

/// The downloads (#55). iOS makes them by itself, also while the app sleeps or is closed, and only over Wi-Fi. What arrived
/// meanwhile is told when the app opens: the session has the same name.
final class Fetcher: NSObject, URLSessionDownloadDelegate {
  struct Order: Decodable {
    let id: String
    let url: String
    let part: String
    let headers: [String: String]
  }
  struct Arrival: Encodable {
    let id: String
    let status: Int
    let kind: String
  }

  private let tell: (Arrival) -> Void
  private lazy var session: URLSession = {
    let how = URLSessionConfiguration.background(withIdentifier: "io.github.davalonie.requiem.downloads")
    how.allowsExpensiveNetworkAccess = false
    how.allowsConstrainedNetworkAccess = false
    how.isDiscretionary = false
    how.sessionSendsLaunchEvents = true
    how.httpMaximumConnectionsPerHost = 2
    return URLSession(configuration: how, delegate: self, delegateQueue: nil)
  }()

  init(tell: @escaping (Arrival) -> Void) {
    self.tell = tell
    super.init()
    _ = session  // It starts to hear at once.
  }

  // The folder of the app has another name after each update: what is kept is the way from it.
  private static func short(_ path: String) -> String {
    path.hasPrefix(NSHomeDirectory()) ? String(path.dropFirst(NSHomeDirectory().count)) : path
  }

  func fetch(_ order: Order) {
    guard let url = URL(string: order.url) else { return tell(Arrival(id: order.id, status: 400, kind: "")) }
    let mark = order.id + "\n" + Self.short(order.part)
    // The app was closed with it on its way.
    session.getAllTasks { [session] tasks in
      if tasks.contains(where: { $0.taskDescription == mark && $0.state == .running }) { return }
      var folder = URL(fileURLWithPath: order.part).deletingLastPathComponent()
      var values = URLResourceValues()
      values.isExcludedFromBackup = true  // It can be downloaded again.
      do { try folder.setResourceValues(values) } catch { NSLog("requiem: the downloads would go into the backup: \(error)") }
      var request = URLRequest(url: url)
      for (name, value) in order.headers { request.setValue(value, forHTTPHeaderField: name) }
      let task = session.downloadTask(with: request)
      task.taskDescription = mark
      task.resume()
    }
  }

  func forget(_ id: String) {
    session.getAllTasks { tasks in
      tasks.filter { $0.taskDescription?.hasPrefix(id + "\n") == true }.forEach { $0.cancel() }
    }
  }

  private func about(_ task: URLSessionTask) -> (id: String, part: URL)? {
    guard let words = task.taskDescription?.split(separator: "\n", maxSplits: 1), words.count == 2 else { return nil }
    return (String(words[0]), URL(fileURLWithPath: NSHomeDirectory() + words[1]))
  }

  func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
    guard let (id, part) = about(downloadTask) else { return }
    let answer = downloadTask.response as? HTTPURLResponse
    var status = answer?.statusCode ?? 0
    if (200..<300).contains(status) {
      do {  // Now: the file goes away when this returns.
        try? FileManager.default.removeItem(at: part)
        try FileManager.default.moveItem(at: location, to: part)
      } catch { status = 500 }
    }
    tell(Arrival(id: id, status: status, kind: answer?.mimeType ?? ""))
  }

  func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
    guard let error = error as NSError?, error.code != NSURLErrorCancelled, let (id, _) = about(task) else { return }
    NSLog("requiem: a download stopped: \(error.domain) \(error.code)")
    tell(Arrival(id: id, status: 0, kind: ""))
  }
}
