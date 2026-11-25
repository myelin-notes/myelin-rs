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

    /// Taps the lab's text field and waits for the soft keyboard, past its one-time
    /// "slide to type" introduction.
    private func focusTextField() {
        at(200, 375).tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        let intro = app.buttons["Continue"]
        if intro.waitForExistence(timeout: 2) { intro.tap() }
        sleep(1)
        screenshot("focused")
    }

    func testTapCounts() {
        for _ in 0..<3 {
            at(40, 143).tap()  // the lab's Tap button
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

    func testKeyboardHidesOnTapOutside() {
        focusTextField()
        screenshot("kb-shown")
        at(360, 143).tap()  // empty space beside the Tap button's readout
        let gone = NSPredicate(format: "count == 0")
        expectation(for: gone, evaluatedWith: app.keyboards)
        waitForExpectations(timeout: 5)
        screenshot("kb-hidden")
    }

    func testSoftKeyboardTyping() {
        XCTAssertEqual(app.keyboards.count, 0)
        focusTextField()
        for key in ["h", "e", "l", "l", "o"] {
            app.keyboards.keys[key].tap()
        }
        sleep(1)
        screenshot("soft-hello")
        app.keyboards.keys["delete"].tap()  // through gpui's backspace binding: "hell"
        sleep(1)
        screenshot("soft-delete")
    }

    // The IME tests need that keyboard as the simulator's only one, e.g.
    // `xcrun simctl spawn <udid> defaults write .GlobalPreferences AppleKeyboards -array
    // 'ja_JP-Romaji@sw=QWERTY-Japanese;hw=Automatic'` (or 'zh_Hans-Pinyin@sw=Pinyin-Simplified;hw=Automatic').
    func testJapaneseIME() throws { try compose("nihon", candidate: "日本") }
    func testChinesePinyinIME() throws { try compose("nihao", candidate: "你好") }

    private func compose(_ keys: String, candidate: String) throws {
        focusTextField()
        sleep(2)
        screenshot("ime-keyboard")
        for key in keys {
            app.keyboards.keys[String(key)].tap()
        }
        sleep(1)
        screenshot("ime-composing")
        let choice = app.descendants(matching: .any)[candidate].firstMatch
        try XCTSkipUnless(choice.waitForExistence(timeout: 3), "IME keyboard not configured: see mobile/ios/README.md")
        choice.tap()
        sleep(1)
        screenshot("ime-committed")
    }

    func testHardwareTypingInField() {
        at(200, 375).tap()
        sleep(1)
        for key in ["a", "b", "c"] {
            app.typeKey(key, modifierFlags: [])
        }
        // XCTest generates no HID event for delete/escape on this simulator's (Canadian)
        // hardware layout, so hardware backspace can't be driven from here.
        sleep(1)
        screenshot("hardware-abc")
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
