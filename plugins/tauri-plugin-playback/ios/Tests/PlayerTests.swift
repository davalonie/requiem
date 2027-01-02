import AVFoundation
import XCTest

@testable import tauri_plugin_playback

/// The real AVPlayer with songs of this phone. What a server does is in tools/lab/iphone_lab.py.
final class PlayerTests: XCTestCase {
  private var heard: [Heard] = []
  private var player: Player!

  override func setUp() {
    heard = []
    player = Player { [weak self] in self?.heard.append($0) }
  }

  override func tearDown() {
    player.run(Told(type: "stop"))
    player = nil
  }

  /// Silence of this many seconds.
  private func song(_ seconds: Double) throws -> Media {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).wav")
    let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 44_100, channels: 1))
    let frames = AVAudioFrameCount(44_100 * seconds)
    let silence = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames))
    silence.frameLength = frames
    try AVAudioFile(forWriting: file, settings: format.settings).write(from: silence)
    return Media(url: file.path, headers: [:])
  }

  private func waits(_ seconds: Double = 8, _ what: String, for it: @escaping () -> Bool) {
    let until = Date() + seconds
    while !it() && Date() < until { RunLoop.current.run(until: Date() + 0.02) }
    XCTAssert(it(), "\(what): \(heard.filter { $0.type != "network" })")
  }

  private func said(_ type: String, _ load: String) -> Heard? { heard.last { $0.type == type && $0.load == load } }

  func testASongStartsWhereItIsAskedAndTheNextOneFollows() throws {
    player.run(Told(type: "load", load: "a", media: try song(8), positionMs: 6_500, play: true))
    player.run(Told(type: "preload", load: "b", media: try song(1)))
    waits("it is ready") { self.said("ready", "a")?.durationMs == 8_000 }
    waits("it plays") { self.said("playing", "a") != nil }
    XCTAssertGreaterThanOrEqual(try XCTUnwrap(said("playing", "a")?.positionMs), 6_400)
    waits("the next one follows") { self.said("transitioned", "b") != nil }
    waits("and ends") { self.said("ended", "b") != nil }
    XCTAssertNil(said("ended", "a"))
    XCTAssertNil(heard.first { $0.type == "failed" })
  }

  func testThePreparedOnePlaysAtOnceWhenItIsAskedFor() throws {
    player.run(Told(type: "load", load: "a", media: try song(20), positionMs: 0, play: true))
    let next = try song(20)
    player.run(Told(type: "preload", load: "b", media: next))
    waits("it plays") { self.said("playing", "a") != nil }
    player.run(Told(type: "load", load: "b", media: next, positionMs: 0, play: true))
    waits("the other plays") { self.said("playing", "b") != nil }
    XCTAssertNil(said("transitioned", "b"), "nobody asked for that news")
    XCTAssertNil(heard.first { $0.type == "failed" })
  }

  func testItWaitsInSilenceAndGoesToASecond() throws {
    player.run(Told(type: "load", load: "a", media: try song(5), positionMs: 0, play: false))
    waits("it is silent") { self.said("paused", "a") != nil }
    player.run(Told(type: "seek", load: "a", positionMs: 3_000))
    waits("it is there") { self.said("paused", "a")?.positionMs == 3_000 }
    player.run(Told(type: "play", load: "a"))
    waits("it plays") { (self.said("playing", "a")?.positionMs ?? 0) >= 2_900 }
    player.run(Told(type: "pause", load: "other"))  // Late, for another one.
    waits("it goes on") { self.said("progress", "a") != nil }
    player.run(Told(type: "pause", load: "a"))
    waits("it pauses") { self.heard.last { $0.type != "network" }?.type == "paused" }
  }

  func testAPreviewStopsAtItsLimit() throws {
    player.run(Told(type: "preview", load: "a", media: try song(20), fromMs: 2_000, limitMs: 1_000))
    waits("it ends") { self.said("ended", "a") != nil }
    XCTAssertNil(heard.first { $0.type == "failed" })
  }

  func testWhatCannotBeReadIsSaidOnce() throws {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).mp3")
    try Data("this is not a song".utf8).write(to: file)
    player.run(Told(type: "load", load: "a", media: Media(url: file.path, headers: [:]), positionMs: 0, play: true))
    player.run(Told(type: "preload", load: "b", media: try song(2)))
    waits("it fails") { self.said("failed", "a") != nil }
    RunLoop.current.run(until: Date() + 1)
    XCTAssertEqual(heard.filter { $0.type == "failed" }.count, 1)
    XCTAssertNil(said("transitioned", "b"), "Core decides what comes after a failure")
  }

  func testACallStopsItAndItComesBackAfter() throws {
    player.run(Told(type: "load", load: "a", media: try song(20), positionMs: 0, play: true))
    waits("it plays") { self.said("playing", "a") != nil }
    interrupt(.began)
    waits("it stops") { self.said("interrupted", "a")?.reason == "focus" }
    interrupt(.ended, resume: true)
    waits("it asks to go on") { self.heard.last { $0.type == "pressed" }?.button == "play" }
  }

  func testAnotherAppThatKeepsTheSoundDoesNotBringItBack() throws {
    player.run(Told(type: "load", load: "a", media: try song(20), positionMs: 0, play: true))
    waits("it plays") { self.said("playing", "a") != nil }
    interrupt(.began)
    waits("it stops") { self.said("interrupted", "a") != nil }
    interrupt(.ended)
    RunLoop.current.run(until: Date() + 0.5)
    XCTAssertNil(heard.first { $0.type == "pressed" })
  }

  func testUnpluggingTheHeadphonesStopsIt() throws {
    player.run(Told(type: "load", load: "a", media: try song(20), positionMs: 0, play: true))
    waits("it plays") { self.said("playing", "a") != nil }
    NotificationCenter.default.post(
      name: AVAudioSession.routeChangeNotification, object: nil,
      userInfo: [AVAudioSessionRouteChangeReasonKey: AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue])
    waits("it stops") { self.said("interrupted", "a")?.reason == "noisy" }
  }

  private func interrupt(_ type: AVAudioSession.InterruptionType, resume: Bool = false) {
    var about: [String: Any] = [AVAudioSessionInterruptionTypeKey: type.rawValue]
    if resume { about[AVAudioSessionInterruptionOptionKey] = AVAudioSession.InterruptionOptions.shouldResume.rawValue }
    NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil, userInfo: about)
  }
}
