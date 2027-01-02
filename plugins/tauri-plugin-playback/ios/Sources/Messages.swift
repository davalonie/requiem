// The documents that `src-tauri/src/phone/player.rs` sends and hears. One flat shape for each side: `type` says which fields come.

struct Media: Decodable {
  /// An address, or the path of a file of this phone.
  let url: String
  let headers: [String: String]
}

struct Told: Decodable {
  let type: String
  var load: String?
  var media: Media?
  var positionMs: Double?
  var play: Bool?
  var fromMs: Double?
  var limitMs: Double?
  var title: String?
  var artist: String?
  var album: String?
  var durationMs: Double?
  var cover: String?
  var next: Bool?
  var previous: Bool?
}

struct Heard: Encodable, Equatable {
  var type: String
  var load: String?
  var positionMs: Int?
  var durationMs: Int?
  var bufferedMs: Int?
  var reason: String?
  var decode: Bool?
  var button: String?
  var online: Bool?
  var metered: Bool?
}
