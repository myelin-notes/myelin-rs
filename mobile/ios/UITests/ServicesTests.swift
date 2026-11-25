import XCTest

// Run after `xcrun simctl openurl booted myelinrs://…`, which makes SpringBoard ask "Open in
// Myelin?". Doesn't launch the app, so a cold launch stays cold.
final class DeepLinkTests: XCTestCase {
    func testWarmOpen() throws {
        XCUIApplication().launch()
        sleep(2)
        XCUIDevice.shared.system.open(URL(string: "myelinrs://test/path")!)
        try confirmOpen()
    }

    func testConfirmOpen() throws { try confirmOpen() }

    private func confirmOpen() throws {
        let open = XCUIApplication(bundleIdentifier: "com.apple.springboard").alerts.buttons["Open"]
        try XCTSkipUnless(open.waitForExistence(timeout: 10), "no \"Open in Myelin?\" alert: run `xcrun simctl openurl booted myelinrs://test/path` just before the test")
        open.tap()
        sleep(4)
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = "opened"
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

// Drives the lab's services row (crates/client/src/lab.rs) on an iPhone simulator in portrait.
// Like InputTests: fixed point coordinates, results read from the attached screenshots.
final class ServicesTests: XCTestCase {
    private let app = XCUIApplication()

    override func setUp() {
        continueAfterFailure = false
        app.launch()
        sleep(2)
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

    private let copy = (39.0, 188.0), paste = (102.0, 188.0), openURL = (180.0, 188.0)
    private let alert = (256.0, 188.0), pickFile = (323.0, 188.0)
    private let saveCred = (52.0, 226.0), loadCred = (141.0, 226.0), haptic = (220.0, 226.0)

    private func tap(_ button: (Double, Double)) {
        at(button.0, button.1).tap()
        sleep(1)
    }

    func testCopyPaste() {
        tap(copy)
        tap(paste)
        screenshot("copy-paste")
    }

    // After `simctl pbcopy`; iOS asks before letting an app read another app's pasteboard.
    func testPasteOnly() {
        tap(paste)
        let allow = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Allow Paste"]
        if allow.waitForExistence(timeout: 2) { allow.tap() }
        sleep(1)
        screenshot("paste-external")
    }

    func testOpenURL() {
        tap(openURL)
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        XCTAssertTrue(safari.wait(for: .runningForeground, timeout: 10))
        sleep(2)
        screenshot("safari")
    }

    func testAlert() {
        tap(alert)
        XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 3))
        screenshot("alert")
        app.alerts.buttons["Cancel"].tap()
        sleep(1)
        screenshot("alert-cancel")
    }

    func testPickFile() {
        tap(pickFile)
        sleep(2)
        screenshot("picker")
        // A file in "On My iPhone" (the simulator's group.com.apple.FileProvider.LocalStorage
        // container) is needed; the picker is remote UI, found through the app's tree.
        app.buttons["Browse"].firstMatch.tap()
        sleep(1)
        screenshot("browse")
        let local = app.staticTexts["On My iPhone"].firstMatch
        if local.waitForExistence(timeout: 3) { local.tap() }
        sleep(1)
        screenshot("local")
        let file = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'm4-test'")).firstMatch
        XCTAssertTrue(file.waitForExistence(timeout: 5))
        at(73, 277).tap()
        sleep(2)
        screenshot("picked")
    }

    func testPickFileCancel() {
        tap(pickFile)
        sleep(2)
        at(309, 111).tap()  // the picker's X
        sleep(1)
        screenshot("cancelled")
    }

    func testSaveCred() {
        tap(saveCred)
        screenshot("cred-saved")
    }

    func testLoadCred() {
        tap(loadCred)
        screenshot("cred-loaded")
    }

    func testHaptic() {
        tap(haptic)
        screenshot("haptic")
    }

    func testCJKAndEmoji() {
        at(200, 375).tap()
        XCTAssertTrue(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        let intro = app.buttons["Continue"]
        if intro.waitForExistence(timeout: 2) { intro.tap() }
        app.typeText("日本語 中文 한국어 😀")
        sleep(1)
        screenshot("cjk")
    }
}
