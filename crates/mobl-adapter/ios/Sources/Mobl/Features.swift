import AuthenticationServices
import StoreKit
import UIKit

// myelin's native features (M5): pencil, store, web_auth, folders. Contract: crates/mobl-adapter/src/*.rs.
// Dispatched from `mobl_invoke` (Services.swift). The iOS port of myelin's tauri plugins.

func moblFeature(_ id: UInt64, _ method: String, _ args: [String: Any]) {
    switch method {
    case "store.purchasePro": runAsync(id) { try await Store.purchase(args["productId"] as? String ?? "") }
    case "store.proEntitlement":
        runAsync(id) { try await Store.entitlement(args["productId"] as? String ?? "", sync: args["sync"] as? Bool ?? false) }
    case "store.storefront": runAsync(id) { await Storefront.current.map { ["countryCode": $0.countryCode] } ?? [:] }  // [:] when the App Store is unreachable
    case "webAuth.authenticate": WebAuth.start(id, args)
    case "webAuth.cancel": complete(id, .success(WebAuth.cancel()))
    case "folders.pick": Folders.pick(id)
    case "folders.readDir", "folders.exists", "folders.createDir", "folders.removeDir", "folders.openRead", "folders.openWrite":
        complete(id, Result { try Folders.call(method, args) })
    default: mobl_complete(id, nil, "unsupported")  // handwriting.* is Android-only
    }
}

/// Completes on the main thread, where Rust expects every bridge answer.
private func runAsync(_ id: UInt64, _ body: @escaping () async throws -> Any?) {
    Task {
        let result: Result<Any?, Error>
        do { result = .success(try await body()) } catch { result = .failure(error) }
        await MainActor.run { complete(id, result) }
    }
}

// MARK: pencil

/// Pencil double-tap and squeeze, as `{"kind","action","x","y"}` events on topic "pencil".
final class PencilGestures: NSObject, UIPencilInteractionDelegate {
    let interaction = UIPencilInteraction()

    override init() {
        super.init()
        interaction.delegate = self
    }

    func pencilInteractionDidTap(_ interaction: UIPencilInteraction) {
        emit("doubleTap", UIPencilInteraction.preferredTapAction, nil)
    }

    // On 17.5+ the system calls this instead of pencilInteractionDidTap, adding the hover pose.
    @available(iOS 17.5, *)
    func pencilInteraction(_ interaction: UIPencilInteraction, didReceiveTap tap: UIPencilInteraction.Tap) {
        emit("doubleTap", UIPencilInteraction.preferredTapAction, tap.hoverPose?.location)
    }

    @available(iOS 17.5, *)
    func pencilInteraction(_ interaction: UIPencilInteraction, didReceiveSqueeze squeeze: UIPencilInteraction.Squeeze) {
        guard squeeze.phase == .ended else { return }
        emit("squeeze", UIPencilInteraction.preferredSqueezeAction, squeeze.hoverPose?.location)
    }

    private func emit(_ kind: String, _ action: UIPencilPreferredAction, _ location: CGPoint?) {
        guard let json = pencilPayload(kind, action, location) else { return }
        mobl_event("pencil", json)
    }
}

func pencilPayload(_ kind: String, _ action: UIPencilPreferredAction, _ location: CGPoint?) -> String? {
    let name: String
    switch action {
    case .switchEraser: name = "switchEraser"
    case .switchPrevious: name = "switchPrevious"
    case .showColorPalette: name = "showColorPalette"
    case .showInkAttributes: name = "showInkAttributes"
    default:
        if #available(iOS 17.5, *), action == .showContextualPalette {
            name = "showContextualPalette"
        } else {
            return nil  // .ignore is the user opting out; .runSystemShortcut is the system's to run.
        }
    }
    var event: [String: Any] = ["kind": kind, "action": name]
    if let location { event["x"] = Double(location.x); event["y"] = Double(location.y) }
    return String(decoding: try! JSONSerialization.data(withJSONObject: event, options: .sortedKeys), as: UTF8.self)
}

// MARK: store

private enum Store {
    static func purchase(_ productId: String) async throws -> Any? {
        guard let product = try await Product.products(for: [productId]).first else {
            throw BridgeError(description: "Pro is not available in the App Store right now.")
        }
        // Cancelled and pending (Ask to Buy) purchases resolve inactive; a pending one
        // shows up in `currentEntitlements` once approved.
        guard case .success(let verification) = try await product.purchase(),
              case .verified(let transaction) = verification
        else { return ["active": false] }
        await transaction.finish()
        return ["active": true, "transactionId": String(transaction.originalID)]
    }

    static func entitlement(_ productId: String, sync: Bool) async throws -> Any? {
        if sync { try await AppStore.sync() }
        for await result in Transaction.currentEntitlements {
            if case .verified(let transaction) = result, transaction.productID == productId,
               transaction.revocationDate == nil {
                return ["active": true, "transactionId": String(transaction.originalID)]
            }
        }
        return ["active": false]
    }
}

// MARK: web auth

private enum WebAuth {
    private static var session: ASWebAuthenticationSession?
    private static var pending: UInt64?
    private static let anchor = Anchor()

    private final class Anchor: NSObject, ASWebAuthenticationPresentationContextProviding {
        func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
            moblController.view.window ?? ASPresentationAnchor()
        }
    }

    static func start(_ id: UInt64, _ args: [String: Any]) {
        guard let url = (args["url"] as? String).flatMap(URL.init(string:)),
              ["http", "https"].contains(url.scheme?.lowercased()) else {
            return complete(id, .failure(BridgeError(description: "The authentication URL must use HTTP or HTTPS.")))
        }
        guard let scheme = args["callbackScheme"] as? String, !scheme.isEmpty else {
            return complete(id, .failure(BridgeError(description: "The authentication callback scheme is required.")))
        }
        guard pending == nil else {
            return complete(id, .failure(BridgeError(description: "Another web authentication session is already active.")))
        }
        let completion: ASWebAuthenticationSession.CompletionHandler = { callback, error in
            DispatchQueue.main.async {
                guard pending == id else { return }  // already answered by cancel()
                clear()
                if let error = error as? ASWebAuthenticationSessionError, error.code == .canceledLogin {
                    complete(id, .failure(BridgeError(description: "OAuth sign-in was cancelled.")))
                } else if let error {
                    complete(id, .failure(error))
                } else if let callback {
                    complete(id, .success(["callbackUrl": callback.absoluteString]))
                } else {
                    complete(id, .failure(BridgeError(description: "Web authentication returned no callback URL.")))
                }
            }
        }
        let session: ASWebAuthenticationSession
        if #available(iOS 17.4, *) {
            session = ASWebAuthenticationSession(url: url, callback: .customScheme(scheme), completionHandler: completion)
        } else {
            session = ASWebAuthenticationSession(url: url, callbackURLScheme: scheme, completionHandler: completion)
        }
        session.presentationContextProvider = anchor
        self.session = session
        pending = id
        if !session.start() {
            clear()
            complete(id, .failure(BridgeError(description: "The web authentication session could not start.")))
        }
    }

    static func cancel() -> Any? {
        if let id = pending, let session {
            clear()
            session.cancel()
            complete(id, .failure(BridgeError(description: "OAuth sign-in was cancelled.")))
        }
        return nil
    }

    private static func clear() { session = nil; pending = nil }
}

// MARK: folders

/// Security-scoped bookmarks in UserDefaults, keyed by an opaque id. Access stays started for the
/// app session, so file descriptors can be opened at any time.
enum Folders {
    private static let key = "mobl.folders"
    private static var resolved: [String: URL] = [:]
    private static var picker: FolderPicker?

    private final class FolderPicker: NSObject, UIDocumentPickerDelegate {
        let id: UInt64
        init(_ id: UInt64) { self.id = id }

        func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
            picker = nil
            guard let url = urls.first, url.startAccessingSecurityScopedResource() else {
                return complete(id, .failure(BridgeError(description: "The folder is not accessible.")))
            }
            do {
                let folder = UUID().uuidString
                var saved = UserDefaults.standard.dictionary(forKey: key) ?? [:]
                saved[folder] = try url.bookmarkData()
                UserDefaults.standard.set(saved, forKey: key)
                resolved[folder] = url
                complete(id, .success(["id": folder, "name": url.lastPathComponent]))
            } catch {
                url.stopAccessingSecurityScopedResource()
                complete(id, .failure(error))
            }
        }

        func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
            picker = nil
            complete(id, .success(nil))
        }
    }

    static func pick(_ id: UInt64) {
        let controller = UIDocumentPickerViewController(forOpeningContentTypes: [.folder])
        let delegate = FolderPicker(id)
        picker = delegate  // the picker's `delegate` is weak
        controller.delegate = delegate
        topController.present(controller, animated: true)
    }

    /// Verifies after a relaunch that every saved bookmark still resolves: `log stream` for "mobl folders".
    static func logSaved() {
        for folder in (UserDefaults.standard.dictionary(forKey: key) ?? [:]).keys {
            NSLog("mobl folders: %@ -> %@", folder, (try? root(folder).path) ?? "unresolved")
        }
    }

    private static func root(_ folder: String) throws -> URL {
        if let url = resolved[folder] { return url }
        guard var saved = UserDefaults.standard.dictionary(forKey: key), let data = saved[folder] as? Data else {
            throw BridgeError(description: "Unknown folder \(folder)")
        }
        var stale = false
        let url = try URL(resolvingBookmarkData: data, bookmarkDataIsStale: &stale)
        guard url.startAccessingSecurityScopedResource() else {
            throw BridgeError(description: "The folder is not accessible.")
        }
        if stale {
            saved[folder] = try url.bookmarkData()
            UserDefaults.standard.set(saved, forKey: key)
        }
        resolved[folder] = url
        return url
    }

    static func call(_ method: String, _ args: [String: Any]) throws -> Any? {
        let relative = args["path"] as? String ?? ""
        let parts = relative.split(separator: "/", omittingEmptySubsequences: true)
        guard !parts.contains("..") else { throw BridgeError(description: "Invalid path \(relative)") }
        let url = parts.reduce(try root(args["id"] as? String ?? "")) { $0.appendingPathComponent(String($1)) }
        let recursive = args["recursive"] as? Bool ?? false
        let files = FileManager.default
        switch method {
        case "folders.readDir":
            return try files.contentsOfDirectory(atPath: url.path).map { name -> [String: Any] in
                var isDir: ObjCBool = false
                files.fileExists(atPath: url.appendingPathComponent(name).path, isDirectory: &isDir)
                return ["name": name, "isDir": isDir.boolValue]
            }
        case "folders.exists": return files.fileExists(atPath: url.path)
        case "folders.createDir": try files.createDirectory(at: url, withIntermediateDirectories: recursive)
        case "folders.removeDir":
            if recursive { try files.removeItem(at: url) } else if rmdir(url.path) != 0 { throw posixError() }
        default:  // openRead / openWrite: the caller owns the descriptor.
            let write = method == "folders.openWrite"
            if write && recursive {
                try files.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            }
            let fd = open(url.path, write ? O_WRONLY | O_CREAT | O_TRUNC : O_RDONLY, 0o644)
            if fd < 0 { throw posixError() }
            return Int(fd)
        }
        return nil
    }

    private static func posixError() -> Error { NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
}
