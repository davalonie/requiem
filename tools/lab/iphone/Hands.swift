import XCTest

/// The eyes and the fingers of tools/lab/iphone_lab.py. That lab, on the Mac, writes what to do next in a folder both see,
/// and reads there what came of it.
final class Hands: XCTestCase {
  private struct Order: Decodable {
    let what: String
    var text = ""
    var kind: String?
    var place: Int?
    /// On the lock screen and the other screens of iOS, not in the app.
    var system: Bool?
  }

  private let app = XCUIApplication(bundleIdentifier: "io.github.davalonie.requiem")
  private let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")

  func testWork() throws {
    let folder = URL(fileURLWithPath: try XCTUnwrap(ProcessInfo.processInfo.environment["REQUIEM_LAB"]))
    continueAfterFailure = true
    app.launchArguments = ["-AppleLanguages", "(es)", "-AppleLocale", "es_ES"]
    for n in 1... {
      let asked = folder.appendingPathComponent("order-\(n).json")
      while !FileManager.default.fileExists(atPath: asked.path) { RunLoop.current.run(until: Date() + 0.05) }
      let order = try JSONDecoder().decode(Order.self, from: Data(contentsOf: asked))
      if order.what == "end" { return }
      let said = try JSONSerialization.data(withJSONObject: ["said": work(order)])
      try said.write(to: folder.appendingPathComponent("answer-\(n).json"), options: .atomic)
    }
  }

  private func work(_ order: Order) -> Any {
    let screen = order.system == true ? system : app
    switch order.what {
    case "open": app.activate()
    case "start": app.launch()
    case "kill": app.terminate()
    case "home": XCUIDevice.shared.press(.home)
    case "lock": XCUIDevice.shared.perform(NSSelectorFromString("pressLockButton"))
    case "state": return app.state.rawValue
    case "tree": return screen.debugDescription
    case "sees": return matching(order, in: screen).firstMatch.exists
    case "value":
      let found = matching(order, in: screen).firstMatch
      return found.exists ? "\(found.value ?? "")" : NSNull()
    case "tap":
      let found = matching(order, in: screen)
      // What opens over the rest comes after it.
      guard let one = (0..<found.count).reversed().map(found.element(boundBy:)).first(where: \.isHittable) else { return false }
      one.tap()
      return true
    case "type":
      let fields = screen.descendants(matching: .any).matching(
        NSPredicate(format: "elementType IN %@", [XCUIElement.ElementType.textField, .secureTextField].map(\.rawValue)))
      let field = fields.element(boundBy: order.place ?? 0)
      guard field.waitForExistence(timeout: 5) else { return false }
      field.tap()
      let before = field.elementType == .secureTextField ? 40 : (field.value as? String ?? "").count
      field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: before) + order.text)
      return true
    default: return NSNull()
    }
    return true
  }

  private func matching(_ order: Order, in screen: XCUIApplication) -> XCUIElementQuery {
    let kinds: [String: XCUIElement.ElementType] = ["button": .button, "slider": .slider, "text": .staticText]
    let said = NSPredicate(format: "label CONTAINS %@", order.text)
    return screen.descendants(matching: order.kind.flatMap { kinds[$0] } ?? .any).matching(said)
  }
}
