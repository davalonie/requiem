import Tauri
import UIKit

/// The way between Rust (`src-tauri/src/phone/sound.rs`) and the player. Each order answers at once: what came of it is heard later.
class PlaybackPlugin: Plugin {
  private struct Start: Decodable {
    let heard: Channel
    let fetched: Channel
  }
  private struct Forget: Decodable { let id: String }
  private struct Address: Decodable { let url: String }
  private var player: Player?
  private var fetcher: Fetcher?

  @objc func start(_ invoke: Invoke) throws {
    let start = try invoke.parseArgs(Start.self)
    fetcher = Fetcher { try? start.fetched.send($0) }
    DispatchQueue.main.async { self.player = Player { try? start.heard.send($0) } }
    invoke.resolve()
  }

  @objc func tell(_ invoke: Invoke) throws {
    let told = try invoke.parseArgs(Told.self)
    DispatchQueue.main.async { self.player?.run(told) }
    invoke.resolve()
  }

  @objc func fetch(_ invoke: Invoke) throws {
    fetcher?.fetch(try invoke.parseArgs(Fetcher.Order.self))
    invoke.resolve()
  }

  @objc func forget(_ invoke: Invoke) throws {
    fetcher?.forget(try invoke.parseArgs(Forget.self).id)
    invoke.resolve()
  }

  /// A link out of the app, in the person's browser.
  @objc func open(_ invoke: Invoke) throws {
    let address = try invoke.parseArgs(Address.self).url
    DispatchQueue.main.async { if let url = URL(string: address) { UIApplication.shared.open(url) } }
    invoke.resolve()
  }
}

@_cdecl("init_plugin_playback")
func initPlugin() -> Plugin { PlaybackPlugin() }
