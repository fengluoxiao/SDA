const fs = require('node:fs');
const path = require('node:path');
const POLICY = 'SDA_TAB_ACCESSORY_ASYNC_LAYOUT_V1';
const SIZE_POLICY = 'SDA_TAB_ACCESSORY_LAYOUT_SIZE_GUARD_V1';
const files = {
  state: 'ios/tabs/bottom-accessory/RNSTabsBottomAccessoryShadowStateProxy.mm',
  host: 'ios/tabs/host/RNSTabsHostComponentView.mm',
  shadow: 'common/cpp/react/renderer/components/rnscreens/RNSTabsBottomAccessoryShadowNode.h',
  descriptor: 'common/cpp/react/renderer/components/rnscreens/RNSTabsBottomAccessoryComponentDescriptor.h',
};
const markers = { state: POLICY, host: POLICY, shadow: SIZE_POLICY, descriptor: SIZE_POLICY };
function replaceOnce(source, from, to) {
  if (source.split(from).length !== 2) throw Error('Unsupported react-native-screens tab accessory source');
  return source.replace(from, to);
}
function patchSource(source, kind) {
  if (source.includes(markers[kind])) return source;
  let text = source.replace(/\r\n/g, '\n');
  if (kind === 'state') {
    text = replaceOnce(text, '#import "RNSTabsBottomAccessoryShadowStateProxy.h"', '#import "RNSTabsBottomAccessoryShadowStateProxy.h"\n#include <cmath>');
    text = replaceOnce(text, '  CGRect _previousFrame;', `  // ${POLICY}: UIKit layout must never synchronously commit a Fabric tree.
  CGRect _previousFrame;
  CGRect _pendingFrame;
  BOOL _frameUpdateScheduled;
  NSUInteger _frameUpdateGeneration;`);
    const begin = text.indexOf('- (void)updateShadowStateWithFrame:');
    const end = text.indexOf('- (void)invalidate', begin);
    if (begin < 0 || end < 0 || !text.slice(begin, end).includes('unstable_Immediate')) throw Error('Unsupported accessory state updater');
    text = text.slice(0, begin) + `- (void)updateShadowStateWithFrame:(CGRect)frame
{
  if (!std::isfinite(frame.origin.x) || !std::isfinite(frame.origin.y) || !std::isfinite(frame.size.width) ||
      !std::isfinite(frame.size.height) || frame.size.width < 0 || frame.size.height < 0) {
    return;
  }
  _pendingFrame = frame;
  if (_frameUpdateScheduled || CGRectEqualToRect(frame, _previousFrame)) {
    return;
  }
  _frameUpdateScheduled = YES;
  const NSUInteger generation = _frameUpdateGeneration;
  __weak RNSTabsBottomAccessoryShadowStateProxy *weakSelf = self;
  dispatch_async(dispatch_get_main_queue(), ^{
    RNSTabsBottomAccessoryShadowStateProxy *strongSelf = weakSelf;
    if (strongSelf == nil || strongSelf->_frameUpdateGeneration != generation) {
      return;
    }
    strongSelf->_frameUpdateScheduled = NO;
    const CGRect latestFrame = strongSelf->_pendingFrame;
    RNSTabsBottomAccessoryComponentView *view = strongSelf->_bottomAccessoryView;
    if (view == nil || view.state == nullptr || CGRectEqualToRect(latestFrame, strongSelf->_previousFrame)) {
      return;
    }
    // Publish only the latest geometry, including its origin for hit testing.
    // Set the receipt before enqueueing so a subsequent layout cannot reenter it.
    strongSelf->_previousFrame = latestFrame;
    auto newState = react::RNSTabsBottomAccessoryState{
        RCTSizeFromCGSize(latestFrame.size), RCTPointFromCGPoint(latestFrame.origin)};
    view.state->updateState(std::move(newState), facebook::react::EventQueue::UpdateMode::Asynchronous);
  });
}

` + text.slice(end);
    text = replaceOnce(text, '- (void)invalidate\n{\n  _previousFrame = CGRectZero;', '- (void)invalidate\n{\n  ++_frameUpdateGeneration;\n  _frameUpdateScheduled = NO;\n  _pendingFrame = CGRectZero;\n  _previousFrame = CGRectZero;');
  } else if (kind === 'host') {
    text = replaceOnce(text, '  UIView *_Nullable _bottomAccessoryWrapperView;', `  UIView *_Nullable _bottomAccessoryWrapperView;
  // ${POLICY}: one accessory identity across playback/library tab changes.
  UITabAccessory *_Nullable _sdaReusableBottomAccessory API_AVAILABLE(ios(26.0));`);
    text = replaceOnce(text, '#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE\n  _bottomAccessoryWrapperView = nil;\n#endif', `#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
  _bottomAccessoryWrapperView = nil;
  if (@available(iOS 26.0, *)) {
    _sdaReusableBottomAccessory = nil;
  }
#endif`);
    const begin = text.indexOf('- (void)applyBottomAccessoryVisibility API_AVAILABLE');
    const end = text.indexOf('#endif // RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE', begin);
    if (begin < 0 || end < 0) throw Error('Unsupported accessory visibility updater');
    text = text.slice(0, begin) + `- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0))
{
  if (_bottomAccessoryWrapperView == nil) {
    _sdaReusableBottomAccessory = nil;
  }
  UITabAccessory *nextAccessory = nil;
  if (_bottomAccessoryWrapperView != nil && !_bottomAccessoryHidden) {
    if (_sdaReusableBottomAccessory == nil ||
        _sdaReusableBottomAccessory.contentView != _bottomAccessoryWrapperView) {
      _sdaReusableBottomAccessory = [[UITabAccessory alloc] initWithContentView:_bottomAccessoryWrapperView];
    }
    nextAccessory = _sdaReusableBottomAccessory;
  }
  if (_controller.bottomAccessory == nextAccessory) {
    return;
  }
  [_controller setBottomAccessory:nextAccessory animated:YES];
}
` + text.slice(end);
  } else if (kind === 'shadow') {
    text = replaceOnce(text, '#include "RNSTabsBottomAccessoryState.h"', '#include "RNSTabsBottomAccessoryState.h"\n#include <yoga/style/Style.h>');
    text = replaceOnce(text, '#pragma mark - Custom interface', `#pragma mark - Custom interface
  // ${SIZE_POLICY}: adopt runs on every clone, including scroll and playback updates.
  // React Native's setSize dirties Yoga unconditionally. Compare the Yoga style
  // (not the last layout result) so unchanged state cannot dirty the whole root.
  void sdaSetSizeIfChanged(Size size) const {
    const auto &style = yogaNode_.style();
    if (style.dimension(yoga::Dimension::Width) == yoga::StyleSizeLength::points(size.width) &&
        style.dimension(yoga::Dimension::Height) == yoga::StyleSizeLength::points(size.height)) {
      return;
    }
    setSize(size);
  }
`);
  } else if (kind === 'descriptor') {
    text = replaceOnce(text, '      tabsBottomAccessoryShadowNode.setSize(stateData.frameSize);', `      // ${SIZE_POLICY}: unchanged native size must preserve clean Yoga layout.
      tabsBottomAccessoryShadowNode.sdaSetSizeIfChanged(stateData.frameSize);`);
  } else throw Error('Unknown tab accessory patch: ' + kind);
  return text;
}
function patchIOSTabAccessory(projectRoot) {
  const root = path.dirname(require.resolve('react-native-screens/package.json', { paths: [projectRoot] }));
  for (const [kind, relative] of Object.entries(files)) {
    const file = path.join(root, relative);
    const before = fs.readFileSync(file, 'utf8');
    const after = patchSource(before, kind);
    if (before !== after) fs.writeFileSync(file, after);
  }
}
module.exports = { patchIOSTabAccessory, patchSource, files, markers, POLICY, SIZE_POLICY };
