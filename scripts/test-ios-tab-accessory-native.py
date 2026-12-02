"""Compile and exercise the generated native update methods with Foundation.

The small input fixtures match react-native-screens 4.30.1's MIT-licensed methods.
UIKit/Fabric stand-ins count submissions; the production patch bodies run unchanged.
"""
from pathlib import Path
import json,re,subprocess,tempfile
root=Path(__file__).resolve().parents[1]
state='''#import "RNSTabsBottomAccessoryShadowStateProxy.h"
@implementation RNSTabsBottomAccessoryShadowStateProxy {
  RNSTabsBottomAccessoryComponentView *__weak _bottomAccessoryView;
  CGRect _previousFrame;
}
- (instancetype)initWithBottomAccessoryView:(RNSTabsBottomAccessoryComponentView *)view
{ if (self=[super init]) {_bottomAccessoryView=view;_previousFrame=CGRectZero;}return self; }
- (void)updateShadowStateWithFrame:(CGRect)frame
{
  if (!CGRectEqualToRect(frame, _previousFrame)) {
    auto newState=react::RNSTabsBottomAccessoryState{frame.size,frame.origin};
    _bottomAccessoryView.state->updateState(std::move(newState),facebook::react::EventQueue::UpdateMode::unstable_Immediate);
    _previousFrame=frame;
  }
}
- (void)invalidate
{
  _previousFrame = CGRectZero;
}
@end
'''
host='''  UIView *_Nullable _bottomAccessoryWrapperView;
#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
  _bottomAccessoryWrapperView = nil;
#endif
- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0))
{ [_controller setBottomAccessory:nil animated:YES]; }
#endif // RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
'''
js="""const fs=require('node:fs'),p=require('./scripts/patch-ios-tab-accessory.cjs');
const x=JSON.parse(fs.readFileSync(0,'utf8')),result={};
for(const kind of ['state','host']){result[kind]=p.patchSource(x[kind],kind);if(p.patchSource(result[kind],kind)!==result[kind])throw Error('patch must be idempotent');}
process.stdout.write(JSON.stringify(result));"""
patched=json.loads(subprocess.check_output(['node','-e',js],cwd=root,input=json.dumps({'state':state,'host':host}).encode()))
state=re.sub(r'^#import[^\n]*\n','',patched['state'],flags=re.M)
method=patched['host'][patched['host'].index('- (void)applyBottomAccessoryVisibility'):patched['host'].index('#endif // RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE')]
prefix=r'''
#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <dispatch/dispatch.h>
#include <memory>
#include <vector>
#include <cassert>
#include <cmath>
namespace facebook::react {
struct EventQueue {enum class UpdateMode {Asynchronous,unstable_Immediate};};
struct RNSTabsBottomAccessoryState {CGSize size;CGPoint origin;};
struct TestState {
 std::vector<RNSTabsBottomAccessoryState> receipts;
 void updateState(RNSTabsBottomAccessoryState&&data,EventQueue::UpdateMode mode) {
  assert(mode==EventQueue::UpdateMode::Asynchronous);receipts.push_back(data);
 }
};
}
namespace react=facebook::react;
static CGSize RCTSizeFromCGSize(CGSize s){return s;}
static CGPoint RCTPointFromCGPoint(CGPoint p){return p;}
@interface RNSTabsBottomAccessoryComponentView:NSObject {
 std::shared_ptr<react::TestState> _testState;
}
- (std::shared_ptr<react::TestState>)state;
- (void)setTestState:(std::shared_ptr<react::TestState>)state;
@end
@implementation RNSTabsBottomAccessoryComponentView
- (instancetype)init {if(self=[super init])_testState=std::make_shared<react::TestState>();return self;}
- (std::shared_ptr<react::TestState>)state {return _testState;}
- (void)setTestState:(std::shared_ptr<react::TestState>)state {_testState=state;}
@end
@interface RNSTabsBottomAccessoryShadowStateProxy:NSObject
- (instancetype)initWithBottomAccessoryView:(RNSTabsBottomAccessoryComponentView*)view;
- (void)updateShadowStateWithFrame:(CGRect)frame;
- (void)invalidate;
@end
'''
host_prefix=r'''
@interface UIView:NSObject @end
@implementation UIView @end
static int allocations=0;
@interface UITabAccessory:NSObject
@property(nonatomic,strong)UIView*contentView;
- (instancetype)initWithContentView:(UIView*)view;
@end
@implementation UITabAccessory
- (instancetype)initWithContentView:(UIView*)view {if(self=[super init]){self.contentView=view;++allocations;}return self;}
@end
@interface TestController:NSObject
@property(nonatomic,strong)UITabAccessory*bottomAccessory;
@property(nonatomic)int submissions;
- (void)setBottomAccessory:(UITabAccessory*)value animated:(BOOL)animated;
@end
@implementation TestController
- (void)setBottomAccessory:(UITabAccessory*)value animated:(BOOL)animated {assert(animated);self.bottomAccessory=value;self.submissions+=1;}
@end
@interface TestHost:NSObject {
@public
 UIView*_bottomAccessoryWrapperView;
 UITabAccessory*_sdaReusableBottomAccessory;
 BOOL _bottomAccessoryHidden;
 TestController*_controller;
}
- (void)applyBottomAccessoryVisibility;
@end
@implementation TestHost
'''
tests=r'''
@end
static void beat(){[[NSRunLoop mainRunLoop]runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.03]];}
int main(){@autoreleasepool{
 auto*view=[RNSTabsBottomAccessoryComponentView new];auto store=view.state;
 auto*proxy=[[RNSTabsBottomAccessoryShadowStateProxy alloc]initWithBottomAccessoryView:view];
 for(int i=1;i<=1000;++i)[proxy updateShadowStateWithFrame:CGRectMake(i,20,200+i,48)];
 assert(store->receipts.empty()); // No synchronous Fabric commit during UIKit layout.
 beat();assert(store->receipts.size()==1);assert(store->receipts.back().size.width==1200);assert(store->receipts.back().origin.x==1000);
 for(int i=0;i<100;++i)[proxy updateShadowStateWithFrame:CGRectMake(1000,20,1200,48)];
 beat();assert(store->receipts.size()==1);
 [proxy updateShadowStateWithFrame:CGRectMake(0,0,900,48)];[proxy invalidate];beat();assert(store->receipts.size()==1);
 [proxy updateShadowStateWithFrame:CGRectMake(8,10,300,48)];[proxy updateShadowStateWithFrame:CGRectMake(0,0,NAN,48)];
 beat();assert(store->receipts.size()==2);assert(store->receipts.back().size.width==300);
 [view setTestState:nullptr];[proxy updateShadowStateWithFrame:CGRectMake(0,0,400,48)];beat();
 [view setTestState:store];[proxy updateShadowStateWithFrame:CGRectMake(0,0,400,48)];beat();assert(store->receipts.size()==3);
 [proxy updateShadowStateWithFrame:CGRectMake(0,0,500,48)];proxy=nil;beat();assert(store->receipts.size()==3);
 auto*h=[TestHost new];h->_controller=[TestController new];h->_bottomAccessoryWrapperView=[UIView new];
 [h applyBottomAccessoryVisibility];auto*identity=h->_controller.bottomAccessory;
 for(int i=0;i<100;++i)[h applyBottomAccessoryVisibility];assert(allocations==1);assert(h->_controller.submissions==1);
 for(int i=0;i<100;++i){h->_bottomAccessoryHidden=YES;[h applyBottomAccessoryVisibility];h->_bottomAccessoryHidden=NO;[h applyBottomAccessoryVisibility];assert(h->_controller.bottomAccessory==identity);}
 assert(allocations==1);h->_bottomAccessoryWrapperView=[UIView new];[h applyBottomAccessoryVisibility];assert(allocations==2);
 h->_bottomAccessoryWrapperView=nil;[h applyBottomAccessoryVisibility];assert(h->_sdaReusableBottomAccessory==nil);assert(h->_controller.bottomAccessory==nil);
 NSLog(@"PASS native tab accessory: 1000 frame notifications coalesce, asynchronous commits, origin retained, invalidation/deallocation safe, 100 hide/show cycles reuse one identity");
}}
'''
with tempfile.TemporaryDirectory(prefix='sda-tab-accessory-') as directory:
    path=Path(directory)/'main.mm';binary=Path(directory)/'test'
    path.write_text(prefix+state+host_prefix+method+tests,encoding='utf-8')
    subprocess.run(['xcrun','clang++','-std=c++20','-fobjc-arc','-fblocks','-framework','Foundation','-framework','CoreGraphics',str(path),'-o',str(binary)],check=True)
    subprocess.run([str(binary)],check=True)
    # Check the exact generated host method against real public UIKit APIs too.
    # The Foundation stand-ins above exercise behavior without an iOS simulator.
    sdk=subprocess.check_output(['xcrun','--sdk','iphoneos','--show-sdk-path'],text=True).strip()
    header_check=Path(directory)/'uikit.mm'
    header_check.write_text('''#import <UIKit/UIKit.h>
@interface SDATestTabsHost:NSObject {
 UIView *_bottomAccessoryWrapperView;
 BOOL _bottomAccessoryHidden;
 UITabAccessory *_sdaReusableBottomAccessory API_AVAILABLE(ios(26.0));
 UITabBarController *_controller;
}
- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0));
@end
@implementation SDATestTabsHost
'''+method+'\n@end\n',encoding='utf-8')
    subprocess.run(['xcrun','--sdk','iphoneos','clang++','-std=c++20','-target','arm64-apple-ios16.4',
                    '-isysroot',sdk,'-fobjc-arc','-Werror=unguarded-availability-new','-fsyntax-only',str(header_check)],check=True)
    print('PASS generated accessory host method against the iPhoneOS UIKit SDK')
