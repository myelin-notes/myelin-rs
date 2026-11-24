import UIKit
@_exported import MoblC

// Rust's `IosPlatform::run` passes this ObjC name to UIApplicationMain.
@objc(MoblAppDelegate)
final class MoblAppDelegate: UIResponder, UIApplicationDelegate {}

// Named in the app's Info.plist scene manifest.
@objc(MoblSceneDelegate)
final class MoblSceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        let controller = MoblViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        self.window = window
        // A CAMetalLayer-backed view defaults to scale 1; Rust reads this as gpui's scale factor.
        controller.view.contentScaleFactor = scene.screen.scale
        // gpui's launch callback runs here, not in didFinishLaunching: under the scene lifecycle
        // the window and view only exist once the scene connects.
        mobl_start(Unmanaged.passUnretained(controller.view).toOpaque())
    }
}

final class MoblViewController: UIViewController {
    override func loadView() {
        view = MoblView()
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        // The run loop retains the link, and the link retains self, for the life of the app.
        CADisplayLink(target: self, selector: #selector(frame)).add(to: .main, forMode: .common)
    }

    @objc private func frame() {
        mobl_frame()
    }
}

final class MoblView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
}
