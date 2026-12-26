import UIKit
import UniformTypeIdentifiers

// Swift half of the system services. Rust declares the `@_cdecl` functions here itself
// (src/ios/native.rs). Every function runs on the main thread. Async work arrives through
// `mobl_invoke` (see bridge.rs) and answers with `mobl_complete`.

/// Set by the scene delegate before `mobl_start`.
var moblController: MoblViewController!

private func cString(_ string: String?) -> UnsafeMutablePointer<CChar>? { string.flatMap { strdup($0) } }

@_cdecl("mobl_clipboard_text")
public func moblClipboardText() -> UnsafeMutablePointer<CChar>? { cString(UIPasteboard.general.string) }

@_cdecl("mobl_clipboard_html")
public func moblClipboardHTML() -> UnsafeMutablePointer<CChar>? {
    cString(UIPasteboard.general.data(forPasteboardType: "public.html").map { String(decoding: $0, as: UTF8.self) })
}

/// PNG bytes, malloc'd for Rust to free.
@_cdecl("mobl_clipboard_image")
public func moblClipboardImage(_ length: UnsafeMutablePointer<Int>) -> UnsafeMutablePointer<UInt8>? {
    guard let data = UIPasteboard.general.image?.pngData() else { return nil }
    let bytes = malloc(data.count)!.assumingMemoryBound(to: UInt8.self)
    data.copyBytes(to: bytes, count: data.count)
    length.pointee = data.count
    return bytes
}

@_cdecl("mobl_clipboard_set_text")
public func moblClipboardSetText(_ text: UnsafePointer<CChar>) { UIPasteboard.general.string = String(cString: text) }

@_cdecl("mobl_clipboard_set_image")
public func moblClipboardSetImage(_ bytes: UnsafePointer<UInt8>, _ length: Int) {
    UIPasteboard.general.image = UIImage(data: Data(bytes: bytes, count: length))
}

@_cdecl("mobl_open_external_url")
public func moblOpenExternalURL(_ url: UnsafePointer<CChar>) {
    if let url = URL(string: String(cString: url)) { UIApplication.shared.open(url) }
}

/// 0 light, 1 dark.
@_cdecl("mobl_appearance")
public func moblAppearance() -> Int32 { moblController.traitCollection.userInterfaceStyle == .dark ? 1 : 0 }

/// ProcessInfo.ThermalState raw value: 0 nominal ... 3 critical.
@_cdecl("mobl_thermal")
public func moblThermal() -> Int32 { Int32(ProcessInfo.processInfo.thermalState.rawValue) }

@_cdecl("mobl_supports_haptics")
public func moblSupportsHaptics() -> Bool { UIDevice.current.userInterfaceIdiom == .phone }

/// gpui's HapticFeedbackStyle: 0 generic, 1 alignment, 2 level change.
@_cdecl("mobl_haptic")
public func moblHaptic(_ style: Int32) {
    switch style {
    case 1: UISelectionFeedbackGenerator().selectionChanged()
    case 2: UIImpactFeedbackGenerator(style: .rigid).impactOccurred()
    default: UIImpactFeedbackGenerator(style: .medium).impactOccurred()
    }
}

@_cdecl("mobl_screen_size")
public func moblScreenSize(_ width: UnsafeMutablePointer<Double>, _ height: UnsafeMutablePointer<Double>) {
    let screen = moblController.view.window?.windowScene?.screen ?? UIScreen.main
    width.pointee = screen.bounds.width
    height.pointee = screen.bounds.height
}

struct BridgeError: Error, CustomStringConvertible {
    let description: String
}

func complete(_ id: UInt64, _ result: Result<Any?, Error>) {
    do {
        let json = try JSONSerialization.data(withJSONObject: try result.get() ?? NSNull(), options: .fragmentsAllowed)
        mobl_complete(id, String(decoding: json, as: UTF8.self), nil)
    } catch {
        mobl_complete(id, nil, "\(error)")
    }
}

private func completeStatus(_ id: UInt64, _ status: OSStatus, _ what: String, ok: Set<OSStatus> = []) {
    let success = status == errSecSuccess || ok.contains(status)
    complete(id, success ? .success(nil) : .failure(BridgeError(description: "\(what) \(status)")))
}

var topController: UIViewController {
    var top: UIViewController = moblController
    while let presented = top.presentedViewController { top = presented }
    return top
}

private var activePicker: DocumentPickerDelegate?

private final class DocumentPickerDelegate: NSObject, UIDocumentPickerDelegate {
    let id: UInt64
    init(id: UInt64) { self.id = id }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        activePicker = nil
        complete(id, .success(urls.map(\.path)))
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        activePicker = nil
        complete(id, .success(nil))
    }
}

private func keychainQuery(_ args: [String: Any]) -> [String: Any] {
    [kSecClass as String: kSecClassInternetPassword, kSecAttrServer as String: args["url"] as? String ?? ""]
}

@_cdecl("mobl_invoke")
public func moblInvoke(_ id: UInt64, _ method: UnsafePointer<CChar>, _ args: UnsafePointer<CChar>) {
    let args = (try? JSONSerialization.jsonObject(with: Data(String(cString: args).utf8))) as? [String: Any] ?? [:]
    switch String(cString: method) {
    case "system.alert":
        let alert = UIAlertController(
            title: args["title"] as? String, message: args["detail"] as? String, preferredStyle: .alert)
        for (index, label) in (args["buttons"] as? [String] ?? []).enumerated() {
            alert.addAction(UIAlertAction(title: label, style: .default) { _ in complete(id, .success(index)) })
        }
        topController.present(alert, animated: true)
    case "system.pickFiles":
        // asCopy: the picker copies the file into the app's tmp/ so Rust can read the path freely.
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: true)
        picker.allowsMultipleSelection = args["multiple"] as? Bool ?? false
        let delegate = DocumentPickerDelegate(id: id)
        activePicker = delegate  // the picker's `delegate` is weak
        picker.delegate = delegate
        topController.present(picker, animated: true)
    case "credentials.write":
        let query = keychainQuery(args)
        SecItemDelete(query as CFDictionary)
        let attributes: [String: Any] = [
            kSecAttrAccount as String: args["username"] as? String ?? "",
            kSecValueData as String: Data((args["password"] as? [Int] ?? []).map { UInt8($0) }),
        ]
        completeStatus(id, SecItemAdd(query.merging(attributes) { $1 } as CFDictionary, nil), "SecItemAdd")
    case "credentials.read":
        let query = keychainQuery(args).merging([
            kSecReturnAttributes as String: true, kSecReturnData as String: true,
        ]) { $1 }
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound { return complete(id, .success(nil)) }
        guard status == errSecSuccess, let found = item as? [String: Any] else {
            return complete(id, .failure(BridgeError(description: "SecItemCopyMatching \(status)")))
        }
        let password = (found[kSecValueData as String] as? Data ?? Data()).map { Int($0) }
        complete(id, .success(["user": found[kSecAttrAccount as String] as? String ?? "", "password": password]))
    case "credentials.delete":
        completeStatus(id, SecItemDelete(keychainQuery(args) as CFDictionary), "SecItemDelete", ok: [errSecItemNotFound])
    default:
        moblFeature(id, String(cString: method), args)
    }
}
