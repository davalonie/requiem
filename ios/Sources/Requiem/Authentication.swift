import Combine
import Foundation
import Security

struct AuthSession: Codable, Equatable, Sendable {
    let serverURL: String
    let sessionId: String
    let username: String
    let userId: String
}

private struct LoginRequest: Encodable {
    let username: String
    let password: String
}

private struct LoginResponse: Decodable {
    let sessionId: String?
    let username: String?
    let userId: String?
}

enum AuthenticationError: LocalizedError {
    case invalidServerURL
    case invalidResponse
    case loginFailed(String)
    case keychain(OSStatus)

    var errorDescription: String? {
        switch self {
        case .invalidServerURL:
            return "Introduce una dirección HTTPS válida del servidor."
        case .invalidResponse:
            return "El servidor devolvió una respuesta de inicio de sesión no válida."
        case .loginFailed(let message):
            return message
        case .keychain:
            return "No se pudo guardar la sesión de forma segura en este dispositivo."
        }
    }
}

enum AuthService {
    static func signIn(server: String, username: String, password: String) async throws -> AuthSession {
        let serverURL = server.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let components = URLComponents(string: serverURL) else {
            throw AuthenticationError.invalidServerURL
        }
        guard
            components.scheme?.lowercased() == "https",
            let host = components.host,
            !host.isEmpty,
            components.user == nil,
            components.password == nil,
            components.query == nil,
            components.fragment == nil,
            components.path.isEmpty || components.path == "/"
        else {
            throw AuthenticationError.invalidServerURL
        }

        var endpointComponents = components
        endpointComponents.path = "/api/login"
        guard let url = endpointComponents.url else {
            throw AuthenticationError.invalidServerURL
        }

        var originComponents = components
        originComponents.path = ""
        guard let origin = originComponents.url?.absoluteString else {
            throw AuthenticationError.invalidServerURL
        }

        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.cachePolicy = .reloadIgnoringLocalAndRemoteCacheData
        request.httpBody = try JSONEncoder().encode(LoginRequest(username: username, password: password))

        let (data, response) = try await URLSession.shared.data(for: request)
        guard let response = response as? HTTPURLResponse else {
            throw AuthenticationError.invalidResponse
        }

        guard (200..<300).contains(response.statusCode) else {
            throw AuthenticationError.loginFailed(errorMessage(from: data, status: response.statusCode))
        }

        let result = try JSONDecoder().decode(LoginResponse.self, from: data)
        guard let sessionId = result.sessionId, let userId = result.userId else {
            throw AuthenticationError.invalidResponse
        }

        return AuthSession(
            serverURL: origin,
            sessionId: sessionId,
            username: result.username ?? username,
            userId: userId
        )
    }

    static func signOut(session: AuthSession) async throws {
        guard let url = URL(string: "\(session.serverURL)/api/logout") else {
            throw AuthenticationError.invalidServerURL
        }

        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue(session.sessionId, forHTTPHeaderField: "X-Session-Id")
        request.cachePolicy = .reloadIgnoringLocalAndRemoteCacheData

        let (data, response) = try await URLSession.shared.data(for: request)
        guard let response = response as? HTTPURLResponse else {
            throw AuthenticationError.invalidResponse
        }
        guard (200..<300).contains(response.statusCode) || response.statusCode == 401 else {
            throw AuthenticationError.loginFailed(errorMessage(from: data, status: response.statusCode))
        }
    }

    private static func errorMessage(from data: Data, status: Int) -> String {
        if let payload = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let detail = payload["detail"] as? String {
            switch detail {
            case "invalid credentials":
                return "Usuario o contraseña incorrectos."
            case "too many login attempts; try again later":
                return "Demasiados intentos. Espera un momento antes de volver a intentarlo."
            case "music server unreachable":
                return "El servidor de música no está disponible."
            default:
                return detail
            }
        }

        switch status {
        case 401:
            return "Usuario o contraseña incorrectos."
        case 429:
            return "Demasiados intentos. Espera un momento antes de volver a intentarlo."
        case 502, 503:
            return "El servidor de música no está disponible."
        default:
            return "No se pudo iniciar sesión (HTTP \(status))."
        }
    }
}

@MainActor
final class AuthStore: ObservableObject {
    @Published private(set) var session: AuthSession?
    @Published private(set) var isSigningIn = false
    @Published var errorMessage: String?

    init() {
        do {
            session = try SessionKeychain.load()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func signIn(server: String, username: String, password: String) async {
        isSigningIn = true
        errorMessage = nil
        defer { isSigningIn = false }

        do {
            let newSession = try await AuthService.signIn(
                server: server,
                username: username,
                password: password
            )
            try SessionKeychain.save(newSession)
            session = newSession
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func signOut() async {
        var serverError: String?
        if let session {
            do {
                try await AuthService.signOut(session: session)
            } catch {
                serverError = error.localizedDescription
            }
        }

        do {
            try SessionKeychain.delete()
            session = nil
            errorMessage = serverError
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

private enum SessionKeychain {
    private static let service = "io.github.davalonie.requiem.session"
    private static let account = "current"

    static func load() throws -> AuthSession? {
        var query = baseQuery
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne

        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound {
            return nil
        }
        guard status == errSecSuccess, let data = result as? Data else {
            throw AuthenticationError.keychain(status)
        }
        return try JSONDecoder().decode(AuthSession.self, from: data)
    }

    static func save(_ session: AuthSession) throws {
        let data = try JSONEncoder().encode(session)
        let status = SecItemUpdate(
            baseQuery as CFDictionary,
            [kSecValueData as String: data] as CFDictionary
        )

        if status == errSecItemNotFound {
            var query = baseQuery
            query[kSecValueData as String] = data
            query[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            let addStatus = SecItemAdd(query as CFDictionary, nil)
            guard addStatus == errSecSuccess else {
                throw AuthenticationError.keychain(addStatus)
            }
        } else if status != errSecSuccess {
            throw AuthenticationError.keychain(status)
        }
    }

    static func delete() throws {
        let status = SecItemDelete(baseQuery as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw AuthenticationError.keychain(status)
        }
    }

    private static var baseQuery: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account
        ]
    }
}
