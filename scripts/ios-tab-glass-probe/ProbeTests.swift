import XCTest

final class ProbeTests: XCTestCase {
  func snapshot(_ app: XCUIApplication, _ name: String) {
    let image = XCTAttachment(screenshot: app.screenshot());image.name = name;image.lifetime = .keepAlways;add(image)
  }
  func runCase(reject: Bool, gate: Bool) {
    let app = XCUIApplication()
    app.launchArguments = (reject ? ["--reject"] : []) + (gate ? ["--gate"] : [])
    app.launch()
    let library = app.tabBars.buttons["资料库"], space = app.tabBars.buttons["空间"]
    XCTAssertTrue(library.waitForExistence(timeout: 20))
    library.tap();space.tap()
    let status = app.staticTexts["probe-status"]
    let target = reject ? "selected=2;rollbacks=0" : "rollbacks=1"
    expectation(for: NSPredicate(format: "label CONTAINS %@", target), evaluatedWith: status)
    waitForExpectations(timeout: 6)
    snapshot(app, reject ? "protected-native-selection" : "baseline-stale-native-selection")
    // Native glass drag with the accessory already present. Do not synthesize
    // UIKit callbacks or replace the real tab-bar gesture recognizers.
    let a = space.coordinate(withNormalizedOffset: CGVector(dx: 0.5,dy: 0.5))
    let b = library.coordinate(withNormalizedOffset: CGVector(dx: 0.5,dy: 0.5))
    a.press(forDuration: 0.1, thenDragTo: b, withVelocity: .slow, thenHoldForDuration: 0.1)
    expectation(for:NSPredicate(format:"label BEGINSWITH %@","selected=1;"),evaluatedWith:status)
    waitForExpectations(timeout:6)
    snapshot(app, reject ? "protected-native-drag" : "baseline-native-drag")
    XCTAssertTrue(library.isHittable);XCTAssertTrue(space.isHittable)
  }
  func testBaseline() {runCase(reject: false,gate: false)}
  func testProtected() {runCase(reject: true,gate: false)}
  func testPureUIKit() {
    let app = XCUIApplication();app.launchArguments = ["--pure"];app.launch()
    let library = app.tabBars.buttons["资料库"], space = app.tabBars.buttons["空间"]
    XCTAssertTrue(library.waitForExistence(timeout: 20));library.tap();space.tap()
    let a = space.coordinate(withNormalizedOffset: CGVector(dx:0.5,dy:0.5))
    let b = library.coordinate(withNormalizedOffset: CGVector(dx:0.5,dy:0.5))
    a.press(forDuration:0.1,thenDragTo:b,withVelocity:.slow,thenHoldForDuration:0.1)
    expectation(for:NSPredicate(format:"label BEGINSWITH %@","selected=1;"),evaluatedWith:app.staticTexts["probe-status"])
    waitForExpectations(timeout:6)
    snapshot(app,"pure-uikit-native-drag")
    XCTAssertTrue(library.isHittable);XCTAssertTrue(space.isHittable)
  }
}
