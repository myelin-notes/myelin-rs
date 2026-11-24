import XCTest

// Drives the client's input lab (crates/client/src/lab.rs) on an iPhone simulator in portrait.
// gpui draws everything on one Metal layer, so there are no accessibility elements: input goes
// to fixed point coordinates, and results are checked on the attached screenshots
// (`xcrun xcresulttool export attachments`).
final class InputTests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app.launch()
        sleep(2)  // gpui's first frame
    }

    private func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    private func screenshot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testTapCounts() {
        for _ in 0..<3 {
            at(40, 81).tap()  // the lab's Tap button
            usleep(600_000)  // beyond gpui's multi-tap interval
        }
        screenshot("taps")
    }

    func testLongPress() {
        at(200, 450).press(forDuration: 1.0)
        screenshot("long-press")
    }

    func testFlingScrollsWithMomentum() {
        screenshot("scroll-before")
        at(200, 760).press(forDuration: 0.05, thenDragTo: at(200, 460), withVelocity: .fast, thenHoldForDuration: 0)
        screenshot("scroll-released")
        sleep(2)
        screenshot("scroll-settled")
    }

    func testHardwareKeys() {
        app.typeKey("a", modifierFlags: [])
        screenshot("key-a")
        // A fresh simulator shows a transient "Keyboard Detected" alert on the first key.
        sleep(2)
        app.typeKey("a", modifierFlags: .command)
        screenshot("key-cmd-a")
    }
}
