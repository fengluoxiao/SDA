"""Exercise the patched accessory methods with the installed React Native's Yoga.

The RN setSize body, accessory guard and descriptor's size-adoption block are
read from the actual dependency files, not mirrored implementations. Only the
surrounding Fabric class plumbing is replaced; Yoga itself is compiled unchanged.
"""
from pathlib import Path
import json, os, re, shutil, subprocess, sys, tempfile

root = Path(__file__).resolve().parents[1]
resolve_js = "process.stdout.write(JSON.stringify(['react-native','react-native-screens'].map(n=>require('path').dirname(require.resolve(n+'/package.json')))))"
rn, screens = map(Path, json.loads(subprocess.check_output(['node', '-e', resolve_js], cwd=root)))
yoga_root = rn / 'ReactCommon/yoga'
screens_cpp = screens / 'common/cpp/react/renderer/components/rnscreens'

def body(text, start):
    begin = text.index(start)
    opening = text.index('{', begin)
    level = 1
    end = opening + 1
    while level:
        level += (text[end] == '{') - (text[end] == '}')
        end += 1
    return text[begin:end]

setter = body((rn / 'ReactCommon/react/renderer/components/view/YogaLayoutableShadowNode.cpp').read_text(encoding='utf-8'), 'void YogaLayoutableShadowNode::setSize(').replace('YogaLayoutableShadowNode::', '')
guard = body((screens_cpp / 'RNSTabsBottomAccessoryShadowNode.h').read_text(encoding='utf-8'), 'void sdaSetSizeIfChanged(')
descriptor = (screens_cpp / 'RNSTabsBottomAccessoryComponentDescriptor.h').read_text(encoding='utf-8')
adoption = body(descriptor, 'if (stateData.frameSize.width')
assert 'sdaSetSizeIfChanged(stateData.frameSize)' in adoption
sources = sorted((yoga_root / 'yoga').rglob('*.cpp'))
assert sources and all('tests' not in source.parts for source in sources)

program = r'''
#include <cassert>
#include <cmath>
#include <iostream>
#include <limits>
#include <yoga/algorithm/CalculateLayout.h>
#include <yoga/node/Node.h>
#include <yoga/style/Style.h>
namespace yoga = facebook::yoga;
struct Size {float width; float height;};
struct Point {float x;float y;};
struct Accessory {
  mutable yoga::Node yogaNode_;
  mutable int sizeWrites = 0;
  Point contentOffset{0, 0};
  void ensureUnsealed() const {++sizeWrites;}
  SETTER
  GUARD
  void adopt(Size size) {
    struct {Size frameSize;} stateData{size};
    auto &tabsBottomAccessoryShadowNode = *this;
    ADOPTION
  }
  void layout() {yoga::calculateLayout(&yogaNode_, NAN, NAN, yoga::Direction::LTR);assert(!yogaNode_.isDirty());}
};
int main() {
  Accessory control;
  control.setSize({390, 52});control.layout();control.sizeWrites = 0;
  for(int i=0;i<1000;++i){control.setSize({390,52});assert(control.yogaNode_.isDirty());control.layout();}
  assert(control.sizeWrites == 1000); // Reproduce the released RN path on real Yoga.
  Accessory accessory;
  accessory.adopt({390,52});assert(accessory.sizeWrites==1);accessory.layout();
  accessory.sizeWrites=0;
  for(int i=0;i<1000;++i){
    accessory.adopt({390,52});assert(!accessory.yogaNode_.isDirty());
    Accessory clone(accessory);clone.adopt({390,52});assert(!clone.yogaNode_.isDirty());assert(clone.sizeWrites==0);
  }
  assert(accessory.sizeWrites==0);
  // Origin remains state-driven; the size optimization must not mutate it.
  accessory.contentOffset={42.5f,734};accessory.adopt({390,52});
  assert(accessory.contentOffset.x==42.5f && accessory.contentOffset.y==734);
  assert(!accessory.yogaNode_.isDirty());
  // Genuine rotations/width changes still invalidate once and use the new size.
  accessory.adopt({844,48});assert(accessory.yogaNode_.isDirty());assert(accessory.sizeWrites==1);accessory.layout();
  accessory.adopt({844,48});assert(!accessory.yogaNode_.isDirty());assert(accessory.sizeWrites==1);
  accessory.adopt({390.125f,52});assert(accessory.yogaNode_.isDirty());accessory.layout();
  accessory.adopt({390.125f,52});assert(!accessory.yogaNode_.isDirty());assert(accessory.sizeWrites==2);
  // Check style units, not last layout dimensions. Percent/auto must become points.
  auto style=accessory.yogaNode_.style();style.setDimension(yoga::Dimension::Width,yoga::StyleSizeLength::percent(100));accessory.yogaNode_.setStyle(style);
  accessory.yogaNode_.setDirty(true);accessory.layout();
  accessory.adopt({390.125f,52});assert(accessory.yogaNode_.isDirty());assert(accessory.sizeWrites==3);accessory.layout();
  accessory.adopt({0,0});assert(!accessory.yogaNode_.isDirty());assert(accessory.sizeWrites==3);
  std::cout << "PASS real Yoga: baseline 1000 unchanged size writes dirty layout 1000 times; patched adoption/clones dirty it 0 times; resize, fractional size, style units and content offset preserved.\n";
}
'''.replace('SETTER', setter).replace('GUARD', guard).replace('ADOPTION', adoption)

with tempfile.TemporaryDirectory(prefix='sda-accessory-yoga-') as directory:
    work = Path(directory)
    source = work / 'main.cpp'
    source.write_text(program, encoding='utf-8')
    if sys.platform == 'win32':
        vswhere = Path(os.environ.get('ProgramFiles(x86)', 'C:/Program Files (x86)')) / 'Microsoft Visual Studio/Installer/vswhere.exe'
        install = subprocess.check_output([str(vswhere), '-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath'], text=True).strip()
        vcvars = Path(install) / 'VC/Auxiliary/Build/vcvars64.bat'
        args = ['/nologo', '/std:c++20', '/EHsc', '/O2', '/I'+str(yoga_root), '/Fe:'+str(work/'test.exe'), str(source), *map(str,sources)]
        # A response file avoids interpolating compiler flags or paths into cmd.
        response = work / 'compile.rsp'
        response.write_text('\n'.join(subprocess.list2cmdline([arg]) for arg in args), encoding='utf-8')
        command = work / 'compile.cmd'
        command.write_text('@echo off\ncall "'+str(vcvars)+'" >nul\nif errorlevel 1 exit /b 1\ncl.exe @"'+str(response)+'" > compile.log 2>&1\nexit /b %errorlevel%\n')
        result = subprocess.run(['cmd.exe','/d','/c',str(command)], cwd=work)
        if result.returncode:
            print((work/'compile.log').read_text(errors='replace'))
            raise SystemExit(result.returncode)
        binary = work/'test.exe'
    else:
        binary = work/'test'
        subprocess.run(['c++','-std=c++20','-O2','-I'+str(yoga_root),str(source),*map(str,sources),'-o',str(binary)],cwd=work,check=True)
    subprocess.run([str(binary)],check=True)
