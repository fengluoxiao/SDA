"""Exercise the production pre-selection preparation and check real UIKit APIs."""
from pathlib import Path
import json,subprocess,tempfile
root=Path(__file__).resolve().parents[1]
fixture='''  UIView *_Nullable _bottomAccessoryWrapperView;
#if RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
  _bottomAccessoryWrapperView = nil;
#endif
- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0))
{ [_controller setBottomAccessory:nil animated:YES]; }
#endif // RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE
'''
js="""const fs=require('fs'),b=require('./scripts/patch-ios-tab-accessory.cjs'),p=require('./scripts/patch-ios-tab-accessory-selection.cjs');let s=b.patchSource(fs.readFileSync(0,'utf8'),'host');s=s.slice(s.indexOf('- (void)applyBottomAccessoryVisibility'),s.indexOf('#endif // RNS_TABS_BOTTOM_ACCESSORY_AVAILABLE'));process.stdout.write(JSON.stringify({prepare:p.prepare,apply:s}));"""
parts=json.loads(subprocess.check_output(['node','-e',js],cwd=root,input=fixture.encode()))
body=parts['prepare']+parts['apply']
prefix=r'''
#import <Foundation/Foundation.h>
#import <dispatch/dispatch.h>
#include <cassert>
@interface UIView:NSObject
@property(nonatomic,strong)UIView*superview;
@property(nonatomic)int layoutCalls;
- (void)layoutIfNeeded;
@end
@implementation UIView
- (void)layoutIfNeeded {++self.layoutCalls;}
@end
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
@property(nonatomic,strong)UIView*tabBar;
@property(nonatomic,strong)NSString*selectedScreen;
@property(nonatomic)int submissions;
- (void)setBottomAccessory:(UITabAccessory*)value animated:(BOOL)animated;
@end
@implementation TestController
- (void)setBottomAccessory:(UITabAccessory*)value animated:(BOOL)animated {assert(animated);self.bottomAccessory=value;++self.submissions;}
@end
@interface RNSTabsHostComponentView:NSObject {
@public
 TestController*_controller;
 UIView*_bottomAccessoryWrapperView;
 UITabAccessory*_sdaReusableBottomAccessory;
 BOOL _bottomAccessoryHidden;
 BOOL _tabBarHidden;
}
- (void)applyBottomAccessoryVisibility;
- (void)sdaPrepareBottomAccessoryForUserSelection:(NSString*)key;
@end
@implementation RNSTabsHostComponentView
'''
tests=r'''
@end
int main(){@autoreleasepool{
 auto*h=[RNSTabsHostComponentView new];h->_controller=[TestController new];
 h->_controller.tabBar=[UIView new];h->_controller.tabBar.superview=[UIView new];
 h->_controller.selectedScreen=@"0";h->_bottomAccessoryWrapperView=[UIView new];h->_bottomAccessoryHidden=YES;
 [h sdaPrepareBottomAccessoryForUserSelection:@"1"];
 assert(h->_controller.bottomAccessory!=nil);assert([h->_controller.selectedScreen isEqualToString:@"0"]);
 assert(h->_controller.submissions==1);assert(h->_controller.tabBar.superview.layoutCalls==1);
 auto*identity=h->_controller.bottomAccessory;
 h->_controller.selectedScreen=@"1";h->_bottomAccessoryHidden=NO;[h applyBottomAccessoryVisibility];
 assert(h->_controller.submissions==1); // React acknowledgement cannot start another width animation.
 [h sdaPrepareBottomAccessoryForUserSelection:@"2"];
 assert(h->_controller.submissions==1);assert(h->_controller.tabBar.superview.layoutCalls==1);
 [h sdaPrepareBottomAccessoryForUserSelection:@"0"];
 assert(h->_controller.bottomAccessory==nil);assert([h->_controller.selectedScreen isEqualToString:@"1"]);
 assert(h->_controller.submissions==2);assert(h->_controller.tabBar.superview.layoutCalls==2);
 h->_bottomAccessoryHidden=YES;[h applyBottomAccessoryVisibility];assert(h->_controller.submissions==2);
 [h sdaPrepareBottomAccessoryForUserSelection:@"2"];assert(h->_controller.bottomAccessory==identity);assert(allocations==1);
 h->_tabBarHidden=YES;[h sdaPrepareBottomAccessoryForUserSelection:@"0"];assert(h->_controller.bottomAccessory==identity);
 h->_tabBarHidden=NO;h->_bottomAccessoryWrapperView=nil;[h sdaPrepareBottomAccessoryForUserSelection:@"0"];assert(allocations==1);
 h->_controller=nil;[h sdaPrepareBottomAccessoryForUserSelection:@"1"];
 NSLog(@"PASS playback exits: accessory prepared before model selection, React acknowledgement is a no-op, system animation retained, identity reused, hidden/no-track guards safe");
}}
'''
with tempfile.TemporaryDirectory(prefix='sda-tab-selection-') as directory:
    directory=Path(directory);source=directory/'test.mm';binary=directory/'test'
    source.write_text(prefix+body+tests)
    subprocess.run(['xcrun','clang++','-std=c++20','-fobjc-arc','-fblocks','-framework','Foundation',str(source),'-o',str(binary)],check=True)
    subprocess.run([str(binary)],check=True)
    sdk=subprocess.check_output(['xcrun','--sdk','iphoneos','--show-sdk-path'],text=True).strip()
    source.write_text('''#import <UIKit/UIKit.h>
@interface RNSTabsHostComponentView:NSObject {
 UITabBarController*_controller;UIView*_bottomAccessoryWrapperView;
 UITabAccessory*_sdaReusableBottomAccessory API_AVAILABLE(ios(26.0));
 BOOL _bottomAccessoryHidden;BOOL _tabBarHidden;
}
- (void)applyBottomAccessoryVisibility API_AVAILABLE(ios(26.0));
- (void)sdaPrepareBottomAccessoryForUserSelection:(NSString*)key API_AVAILABLE(ios(26.0));
@end
@implementation RNSTabsHostComponentView
'''+body+'\n@end\n')
    subprocess.run(['xcrun','--sdk','iphoneos','clang++','-std=c++20','-target','arm64-apple-ios16.4','-isysroot',sdk,'-fobjc-arc','-Werror=unguarded-availability-new','-fsyntax-only',str(source)],check=True)
    print('PASS production preparation method against the real iPhoneOS UIKit SDK')
