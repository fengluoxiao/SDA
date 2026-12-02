const {withPodfileProperties,withXcodeProject,withDangerousMod}=require('@expo/config-plugins');
module.exports=function(config){
 config=withDangerousMod(config,['ios',async mod=>{
  require('../../../scripts/patch-ios-scene-frame-rate.cjs').patchIOSSceneFrameRates(mod.modRequest.projectRoot);
  require('../../../scripts/patch-ios-tab-accessory.cjs').patchIOSTabAccessory(mod.modRequest.projectRoot);
  require('../../../scripts/patch-ios-tab-accessory-selection.cjs').patchIOSTabAccessorySelection(mod.modRequest.projectRoot);
  return mod;
 }]);
 config=withPodfileProperties(config,mod=>{
  mod.modResults['ios.deploymentTarget']='16.4';
  mod.modResults['newArchEnabled']='true';
  return mod;
 });
 return withXcodeProject(config,mod=>{
  for(const item of Object.values(mod.modResults.pbxXCBuildConfigurationSection())) {
   if(item && item.buildSettings && item.buildSettings.IPHONEOS_DEPLOYMENT_TARGET) item.buildSettings.IPHONEOS_DEPLOYMENT_TARGET='16.4';
  }
  return mod;
 });
};
