import XCTest

final class ProbeTests: XCTestCase {
  func snapshot(_ app: XCUIApplication,_ name:String) {
    let image=XCTAttachment(screenshot:app.screenshot());image.name=name;image.lifetime = .keepAlways;add(image)
  }
  func waitFor(_ app:XCUIApplication,index:Int,accessory:Bool) {
    let expected="selected=\(index);accessory=\(accessory ? 1 : 0);settled=\(index);"
    expectation(for:NSPredicate(format:"label BEGINSWITH %@",expected),evaluatedWith:app.staticTexts["probe-status"])
    waitForExpectations(timeout:8)
  }
  func playbackExits(nativePrepared:Bool) {
    let app=XCUIApplication();app.launchArguments=nativePrepared ? ["--native-prepared"] : [];app.launch()
    let playback=app.tabBars.buttons["播放"]
    XCTAssertTrue(playback.waitForExistence(timeout:20));waitFor(app,index:0,accessory:false)
    // Every measured exit starts on playback with no mini player. These are
    // the user's failing transitions; do not substitute library <-> space drags.
    for (name,index) in [("资料库",1),("空间",2)] {
      app.tabBars.buttons[name].tap();waitFor(app,index:index,accessory:true)
      snapshot(app,"playback-to-\(index)-\(nativePrepared ? "native" : "late")")
      playback.tap();waitFor(app,index:0,accessory:false)
      snapshot(app,"return-to-playback-\(index)-\(nativePrepared ? "native" : "late")")
    }
    let status=app.staticTexts["probe-status"].label
    XCTAssertTrue(status.contains(nativePrepared ? "lateWrites=0;earlyWrites=4" : "lateWrites=4;earlyWrites=0"))
  }
  func testLateBridgePlaybackExits(){playbackExits(nativePrepared:false)}
  func testNativePreparedPlaybackExits(){playbackExits(nativePrepared:true)}
}
