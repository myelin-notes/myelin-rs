import UIKit
@_exported import MoblC

// Rust's `IosPlatform::run` passes this ObjC name to UIApplicationMain.
@objc(MoblAppDelegate)
final class MoblAppDelegate: UIResponder, UIApplicationDelegate {
    func applicationDidReceiveMemoryWarning(_ application: UIApplication) {
        mobl_memory_warning()
    }
}

// Named in the app's Info.plist scene manifest.
@objc(MoblSceneDelegate)
final class MoblSceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private let controller = MoblViewController()

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.rootViewController = controller
        window.makeKeyAndVisible()
        self.window = window
        // A CAMetalLayer-backed view defaults to scale 1; Rust reads this as gpui's scale factor.
        controller.view.contentScaleFactor = scene.screen.scale
        // gpui's launch callback runs here, not in didFinishLaunching: under the scene lifecycle
        // the window and view only exist once the scene connects.
        mobl_start(Unmanaged.passUnretained(controller.view).toOpaque())
    }

    func sceneWillEnterForeground(_ scene: UIScene) {
        mobl_lifecycle(MOBL_FOREGROUND)
        setFramesPaused(false)
    }

    func sceneDidBecomeActive(_ scene: UIScene) {
        mobl_lifecycle(MOBL_ACTIVE)
    }

    func sceneWillResignActive(_ scene: UIScene) {
        mobl_lifecycle(MOBL_INACTIVE)
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        // Before Rust hears of it: iOS terminates apps that submit GPU work in the background.
        setFramesPaused(true)
        mobl_lifecycle(MOBL_BACKGROUND)
    }

    private func setFramesPaused(_ paused: Bool) {
        controller.displayLink.isPaused = paused
        NSLog("mobl: display link %@", paused ? "paused" : "resumed")
    }
}

final class MoblViewController: UIViewController {
    // The run loop retains the link, and the link retains self, for the life of the app.
    lazy var displayLink = CADisplayLink(target: self, selector: #selector(frame))

    override func loadView() {
        view = MoblView()
        // UIKit animates the bounds on rotation; the default `.resize` would stretch the
        // new-size frame across them. Instead it stays unscaled, anchored top-left (Core
        // Animation's "bottom" is the top in UIKit's flipped coordinates), and clipped. The
        // bounds it doesn't cover yet show the background color, not black.
        view.layer.contentsGravity = .bottomLeft
        view.clipsToBounds = true
        view.backgroundColor = .systemBackground
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        displayLink.add(to: .main, forMode: .common)
    }

    @objc private func frame() {
        mobl_frame()
    }
}

final class MoblView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }

    override func layoutSubviews() {
        super.layoutSubviews()
        // Rust redraws synchronously at the new size; presenting inside this layout transaction
        // makes the new frame appear together with the new bounds, never the old frame in them.
        let layer = self.layer as! CAMetalLayer
        layer.presentsWithTransaction = true
        mobl_resize()
        layer.presentsWithTransaction = false
    }
}
