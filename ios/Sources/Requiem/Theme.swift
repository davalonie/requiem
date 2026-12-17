import SwiftUI

enum RequiemTheme {
    static let background = Color(hex: "121015")
    static let surface = Color(hex: "211C29")
    static let accent = Color(hex: "C4A3FF")
    static let accentHover = Color(hex: "DDC7FF")
    static let success = Color(hex: "2EC4B6")
    static let text = Color(hex: "EEEEEE")
    static let muted = Color(hex: "B3B3B3")
}

extension Color {
    init(hex: String) {
        let hex = hex.trimmingCharacters(in: CharacterSet.alphanumerics.inverted)
        var value: UInt64 = 0
        Scanner(string: hex).scanHexInt64(&value)

        let red = Double((value >> 16) & 0xFF) / 255
        let green = Double((value >> 8) & 0xFF) / 255
        let blue = Double(value & 0xFF) / 255
        self.init(.sRGB, red: red, green: green, blue: blue, opacity: 1)
    }
}
