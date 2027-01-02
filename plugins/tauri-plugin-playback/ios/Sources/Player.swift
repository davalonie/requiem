import AVFoundation
import MediaPlayer
import Network
import UIKit

/// The iPhone's player (#55): the song that plays and the one Requiem Core said comes next, nothing else. The queue lives in
/// Core. Each song carries the load it belongs to, so a late answer never moves the wrong one. Main thread only.
final class Player: NSObject {
  private struct Loaded {
    let load: String
    let item: AVPlayerItem
  }

  private let tell: (Heard) -> Void
  private let player = AVQueuePlayer()
  /// What `player` has: the song that plays and, behind it, the prepared one.
  private var loads: [Loaded] = []
  /// Core wants it to sound.
  private var wanted = false
  /// The second to start at, until the song is open.
  private var startAt: CMTime?
  private var seeking = false
  private var saidReady = false
  private var saidFailed = false
  private var last: String?
  /// How far the current song was heard, in ms. Once an item is over, it no longer says it.
  private var reached = 0
  private var song: [String: Any] = [:]
  private var watching: [NSKeyValueObservation] = []
  private var watchingItems: [NSKeyValueObservation] = []
  private var ticker: Any?
  private let network = NWPathMonitor()
  private var resumes = false

  init(tell: @escaping (Heard) -> Void) {
    self.tell = tell
    super.init()
    player.actionAtItemEnd = .advance
    player.allowsExternalPlayback = false
    try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default)
    watch()
    buttons()
  }

  deinit {
    if let ticker { player.removeTimeObserver(ticker) }
    network.cancel()
  }

  // MARK: What Core wants

  func run(_ told: Told) {
    switch told.type {
    case "load":
      guard let load = told.load, let media = told.media else { return }
      open(load, media, at: told.positionMs ?? 0, play: told.play ?? false)
    case "preview":
      guard let load = told.load, let media = told.media else { return }
      let from = told.fromMs ?? 0
      open(load, media, at: from, play: true)
      loads.first?.item.forwardPlaybackEndTime = time(from + (told.limitMs ?? 10_000))
    case "preload":
      guard let load = told.load, let media = told.media, let current = loads.first else { return }
      forgetPrepared()
      let next = Loaded(load: load, item: item(media))
      guard player.canInsert(next.item, after: current.item) else { return }
      player.insert(next.item, after: current.item)
      loads.append(next)
      watchItems()
    case "cancelPreload":
      if loads.dropFirst().first?.load == told.load { forgetPrepared() }
    case "play" where told.load == loads.first?.load:
      wanted = true
      resumes = false
      start()
    case "pause" where told.load == loads.first?.load:
      wanted = false
      resumes = false
      let silent = player.timeControlStatus == .paused
      player.pause()
      if silent { say("paused") }  // It has no change to tell.
    case "seek" where told.load == loads.first?.load:
      seek(to: time(told.positionMs ?? 0))
    case "stop":
      clear()
      wanted = false
      song = [:]
      MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
      try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    case "haptic":
      UIImpactFeedbackGenerator(style: .medium).impactOccurred()
    case "song":
      show(told)
    case "steps":
      let center = MPRemoteCommandCenter.shared()
      center.nextTrackCommand.isEnabled = told.next ?? true
      center.previousTrackCommand.isEnabled = told.previous ?? true
    default:
      break
    }
  }

  private func open(_ load: String, _ media: Media, at ms: Double, play: Bool) {
    wanted = play
    // The prepared one, already open, goes on from there.
    if loads.count > 1, loads[1].load == load, loads[1].item.status != .failed, ms == 0 {
      saidReady = false
      saidFailed = false
      last = nil
      reached = 0
      let prepared = loads[1]
      loads = [prepared]
      player.advanceToNextItem()
      watchItems()
      changed(prepared.item)
      if play { start() }
      return
    }
    clear()
    let made = Loaded(load: load, item: item(media))
    loads = [made]
    startAt = ms > 0 ? time(ms) : nil
    watchItems()
    player.insert(made.item, after: nil)
    if play { start() }
  }

  private func clear() {
    watchingItems = []
    loads = []
    startAt = nil
    seeking = false
    saidReady = false
    saidFailed = false
    last = nil
    reached = 0
    player.pause()
    player.removeAllItems()
  }

  private func forgetPrepared() {
    guard loads.count > 1 else { return }
    player.remove(loads.removeLast().item)
    watchItems()
  }

  private func item(_ media: Media) -> AVPlayerItem {
    if media.url.hasPrefix("/") { return AVPlayerItem(url: URL(fileURLWithPath: media.url)) }
    guard let url = URL(string: media.url) else { return AVPlayerItem(url: URL(fileURLWithPath: "/nothing")) }
    let asset = AVURLAsset(url: url, options: ["AVURLAssetHTTPHeaderFieldsKey": media.headers])
    return AVPlayerItem(asset: asset)
  }

  private func start() {
    guard wanted, startAt == nil, !seeking else { return }  // It starts once it is at its second.
    try? AVAudioSession.sharedInstance().setActive(true)
    player.play()
  }

  private func seek(to time: CMTime) {
    guard let current = loads.first else { return }
    guard current.item.status == .readyToPlay else {
      startAt = time
      return
    }
    startAt = nil
    seeking = true
    current.item.seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] done in
      DispatchQueue.main.async {
        guard let self, self.loads.first?.load == current.load, done else { return }  // Another seek is on its way.
        self.seeking = false
        self.reached = self.position()
        if self.wanted { self.start() }
        self.place()
        self.say(self.wanted ? "progress" : "paused")
      }
    }
  }

  // MARK: What really happened

  private func say(_ type: String) {
    guard let load = loads.first?.load else { return }
    let first = type != last
    if type != "progress" {
      last = type
      if first { place() }
    }
    tell(Heard(type: type, load: load, positionMs: position(), bufferedMs: type == "progress" ? buffered() : nil))
  }

  private func position() -> Int {
    if let startAt { return ms(startAt) ?? 0 }
    return max(0, ms(player.currentTime()) ?? 0)
  }

  private func buffered() -> Int {
    let now = player.currentTime()
    let ranges = loads.first?.item.loadedTimeRanges.map(\.timeRangeValue) ?? []
    let here = ranges.first { $0.start <= now && now <= $0.end }
    return here.flatMap { ms($0.end) } ?? 0
  }

  private func watch() {
    watching = [
      player.observe(\.timeControlStatus) { [weak self] _, _ in self?.later { $0.flow() } },
      player.observe(\.currentItem) { [weak self] player, _ in
        let item = player.currentItem
        self?.later { $0.changed(item) }
      },
    ]
    ticker = player.addPeriodicTimeObserver(forInterval: CMTime(value: 1, timescale: 2), queue: .main) {
      [weak self] _ in
      guard let self, self.player.timeControlStatus == .playing, !self.seeking, self.startAt == nil else { return }
      self.reached = self.position()
      self.say("progress")
    }
    let center = NotificationCenter.default
    let heard: [(Notification.Name, Selector)] = [
      (.AVPlayerItemDidPlayToEndTime, #selector(ended)),
      (.AVPlayerItemFailedToPlayToEndTime, #selector(stopped)),
      (AVAudioSession.interruptionNotification, #selector(interrupted)),
      (AVAudioSession.routeChangeNotification, #selector(routeChanged)),
      (AVAudioSession.mediaServicesWereResetNotification, #selector(engineLost)),
    ]
    for (name, selector) in heard { center.addObserver(self, selector: selector, name: name, object: nil) }
    network.pathUpdateHandler = { [weak self] path in
      self?.tell(Heard(type: "network", online: path.status == .satisfied, metered: path.isExpensive || path.isConstrained))
    }
    network.start(queue: .main)
  }

  private func later(_ run: @escaping (Player) -> Void) {
    DispatchQueue.main.async { [weak self] in
      if let self { run(self) }
    }
  }

  private func watchItems() {
    watchingItems = loads.map { loaded in
      loaded.item.observe(\.status, options: [.initial]) { [weak self] _, _ in self?.later { $0.opened(loaded.load) } }
    }
  }

  private func opened(_ load: String) {
    guard let at = loads.firstIndex(where: { $0.load == load }) else { return }
    let item = loads[at].item
    if item.status == .failed {
      if at == 0 { failed(item.error) } else { forgetPrepared() }  // Its turn has not come: it is asked for again then.
      return
    }
    guard at == 0, item.status == .readyToPlay, !saidReady else { return }
    saidReady = true
    tell(Heard(type: "ready", load: load, durationMs: ms(item.duration)))
    if let startAt { seek(to: startAt) } else if wanted { start() } else { say("paused") }
  }

  private func flow() {
    guard loads.first != nil, !seeking, startAt == nil else { return }
    switch player.timeControlStatus {
    case .playing: say("playing")
    case .waitingToPlayAtSpecifiedRate: if wanted, last != "waiting" { say("waiting") }
    case .paused: if !wanted, saidReady, last != "paused" { say("paused") }
    @unknown default: break
    }
  }

  /// The prepared song took its turn by itself.
  private func changed(_ item: AVPlayerItem?) {
    guard let item, item !== loads.first?.item, loads.count > 1, loads[1].item === item else {
      if let first = loads.first, first.item === item { opened(first.load) }
      return
    }
    // A song that broke also lets the next one in. It is the same song that must go on.
    let ended = loads[0].item
    if ended.error != nil || cut(ended) { return failed(ended.error) }
    loads.removeFirst()
    saidReady = false
    saidFailed = false
    last = nil
    reached = 0
    tell(Heard(type: "transitioned", load: loads[0].load))
    opened(loads[0].load)
    flow()
  }

  @objc private func ended(_ note: Notification) {
    let item = note.object as? AVPlayerItem
    later { me in
      guard let current = me.loads.first, current.item === item, me.loads.count == 1 else { return }
      if !current.item.forwardPlaybackEndTime.isValid, me.cut(current.item) { return me.failed(nil) }
      me.wanted = false
      me.tell(Heard(type: "ended", load: current.load))
      me.place()
    }
  }

  /// It stopped long before its end: the connection was lost.
  private func cut(_ item: AVPlayerItem) -> Bool {
    guard let whole = ms(item.duration) else { return false }
    return reached + 3_000 < whole
  }

  @objc private func stopped(_ note: Notification) {
    let item = note.object as? AVPlayerItem
    let error = note.userInfo?[AVPlayerItemFailedToPlayToEndTimeErrorKey] as? Error
    later { if $0.loads.first?.item === item { $0.failed(error) } }
  }

  private func failed(_ error: Error?) {
    guard let load = loads.first?.load, !saidFailed else { return }
    saidFailed = true
    let at = startAt.flatMap { ms($0) } ?? reached
    // Not to go on to the next one: Core asks for this one again, or for another.
    loads = Array(loads.prefix(1))
    watchingItems = []
    player.removeAllItems()
    let why = error as NSError?
    NSLog("requiem: a song stopped: \(why?.domain ?? "-") \(why?.code ?? 0) \((why?.userInfo[NSUnderlyingErrorKey] as? NSError)?.code ?? 0)")
    let format: [AVError.Code] = [
      .decodeFailed, .decoderNotFound, .fileFormatNotRecognized, .failedToParse, .contentIsNotAuthorized, .fileFailedToParse,
      .undecodableMediaData,
    ]
    let decode = why?.domain == AVFoundationErrorDomain && format.contains { $0.rawValue == why?.code }
    tell(Heard(type: "failed", load: load, positionMs: at, decode: decode))
  }

  // MARK: The rest of the phone

  @objc private func interrupted(_ note: Notification) {
    let about = note.userInfo ?? [:]
    let began = about[AVAudioSessionInterruptionTypeKey] as? UInt == AVAudioSession.InterruptionType.began.rawValue
    let options = AVAudioSession.InterruptionOptions(rawValue: about[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0)
    later { me in
      if began {
        guard me.wanted else { return }
        me.lost("focus")
        me.resumes = true
      } else if me.resumes {
        me.resumes = false
        // A call that ended. Another app that keeps the sound does not say this.
        if options.contains(.shouldResume) { me.tell(Heard(type: "pressed", button: "play")) }
      }
    }
  }

  @objc private func routeChanged(_ note: Notification) {
    let reason = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
    guard reason == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue else { return }
    later { if $0.wanted { $0.lost("noisy") } }  // The headphones or the car went away.
  }

  @objc private func engineLost() {
    later { me in
      guard let load = me.loads.first?.load else { return }
      me.clear()
      me.wanted = false
      try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default)
      me.tell(Heard(type: "interrupted", load: load, reason: "engineLost"))
    }
  }

  private func lost(_ reason: String) {
    guard let load = loads.first?.load else { return }
    wanted = false
    player.pause()
    say("progress")
    last = "paused"
    tell(Heard(type: "interrupted", load: load, reason: reason))
    place()
  }

  private func buttons() {
    let center = MPRemoteCommandCenter.shared()
    let simple: [(MPRemoteCommand, String)] = [
      (center.playCommand, "play"), (center.pauseCommand, "pause"), (center.togglePlayPauseCommand, "toggle"),
      (center.nextTrackCommand, "next"), (center.previousTrackCommand, "previous"),
    ]
    for (command, button) in simple {
      command.addTarget { [weak self] _ in
        guard let self, !self.loads.isEmpty || !self.song.isEmpty else { return .noActionableNowPlayingItem }
        self.tell(Heard(type: "pressed", button: button))
        return .success
      }
    }
    center.changePlaybackPositionCommand.addTarget { [weak self] event in
      guard let self, let event = event as? MPChangePlaybackPositionCommandEvent else { return .commandFailed }
      self.tell(Heard(type: "pressed", positionMs: Int(event.positionTime * 1_000), button: "seek"))
      return .success
    }
  }

  private func show(_ told: Told) {
    song = [
      MPMediaItemPropertyTitle: told.title ?? "", MPMediaItemPropertyArtist: told.artist ?? "",
      MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
    ]
    song[MPMediaItemPropertyAlbumTitle] = told.album
    song[MPMediaItemPropertyPlaybackDuration] = told.durationMs.map { $0 / 1_000 }
    if let cover = told.cover, let image = UIImage(data: (try? Data(contentsOf: URL(fileURLWithPath: cover))) ?? Data()) {
      song[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize: image.size) { _ in image }
    }
    place()
  }

  /// The lock screen counts by itself from here.
  private func place() {
    guard !song.isEmpty else { return }
    var now = song
    now[MPNowPlayingInfoPropertyElapsedPlaybackTime] = Double(position()) / 1_000
    now[MPNowPlayingInfoPropertyPlaybackRate] = player.timeControlStatus == .playing ? 1.0 : 0.0
    now[MPNowPlayingInfoPropertyDefaultPlaybackRate] = 1.0
    MPNowPlayingInfoCenter.default().nowPlayingInfo = now
  }

  private func time(_ ms: Double) -> CMTime { CMTime(value: CMTimeValue(ms), timescale: 1_000) }

  private func ms(_ time: CMTime) -> Int? { time.isNumeric ? Int(time.seconds * 1_000) : nil }
}
