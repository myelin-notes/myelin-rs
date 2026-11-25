import XCTest

// Drives the lab's features row (crates/client/src/lab.rs) on an iPhone simulator in portrait.
// Like ServicesTests: fixed point coordinates, results read from the attached screenshots.
final class FeaturesTests: XCTestCase {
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

    // `lines`: how many lines the info line above the buttons currently wraps to (19pt each).
    private func tap(_ button: (Double, Double), lines: Double = 1) {
        at(button.0, button.1 + 19 * (lines - 1)).tap()
        sleep(2)
    }

    private let recognize = (63.0, 292.0), pro = (164.0, 292.0), buy = (246.0, 292.0), storefront = (329.0, 292.0)
    private let auth = (52.0, 331.0), cancelAuth = (145.0, 331.0), pickFolder = (241.0, 331.0), folderTest = (333.0, 331.0)

    func testRecognize() {
        tap(recognize)
        screenshot("recognize")
    }

    // Needs the scheme's StoreKit configuration (Myelin.storekit). Xcode applies it to runs it
    // launches; plain xcodebuild on the iOS 26.5 simulator does not (Pro is then "not available").
    // The purchase sheet is system UI.
    func testStore() throws {
        tap(pro)
        screenshot("pro-before")
        tap(buy, lines: 2)
        screenshot("buy-sheet")
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        var found = false
        for root in [app, springboard] {
            let confirm = root.buttons.matching(NSPredicate(format: "label IN {'Buy', 'Subscribe'}")).firstMatch
            if confirm.waitForExistence(timeout: 3) { confirm.tap(); found = true; break }
        }
        try XCTSkipUnless(found, "no purchase sheet: the scheme's StoreKit configuration is only applied when run from Xcode")
        sleep(2)
        screenshot("buy-confirmed")
        // Sandbox sign-in/confirmation after the first tap.
        for root in [app, springboard] {
            for label in ["Continue", "OK", "Done"] {
                let button = root.buttons[label]
                if button.waitForExistence(timeout: 2) { button.tap() }
            }
        }
        sleep(3)
        screenshot("purchase")
        tap(pro, lines: 3)
        screenshot("pro-after")
        tap(storefront, lines: 3)
        screenshot("storefront")
    }

    func testWebAuth() {
        tap(auth)
        sleep(2)
        screenshot("auth-sheet")
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let continueButton = springboard.alerts.buttons["Continue"]
        if continueButton.waitForExistence(timeout: 3) { continueButton.tap() }
        sleep(3)
        screenshot("auth-page")
        app.buttons["Cancel"].firstMatch.tap()
        sleep(1)
        screenshot("auth-cancelled")
    }

    // Pick a folder in "On My iPhone", then run the round trip. Needs a folder there ("m5-folder").
    func testFolders() {
        tap(pickFolder)
        sleep(2)
        screenshot("folder-picker")
        app.buttons["Browse"].firstMatch.tap()
        sleep(1)
        let local = app.staticTexts["On My iPhone"].firstMatch
        if local.waitForExistence(timeout: 3) { local.tap() }
        sleep(1)
        let folder = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'm5-folder'")).firstMatch
        XCTAssertTrue(folder.waitForExistence(timeout: 5))
        screenshot("folder-local")
        folder.tap()
        sleep(1)
        screenshot("folder-inside")
        app.buttons["Open"].firstMatch.tap()
        sleep(2)
        screenshot("folder-picked")
        tap(folderTest, lines: 3)
        screenshot("folder-test")
    }
}
