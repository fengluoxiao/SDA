import ExpoModulesCore
import AVFoundation
import MediaPlayer
import UIKit

// Keep Apple's slider geometry and touch area; center its public layout rect.
private final class CenteredSystemVolumeView: MPVolumeView {
 override func volumeSliderRect(forBounds bounds: CGRect) -> CGRect {
  var rect = super.volumeSliderRect(forBounds: bounds)
  rect.origin.y = bounds.midY - rect.height / 2
  return rect
 }
}

// The full 44pt surface stays fixed while only the system track grows. A tap
// never reaches MPVolumeView's slider, so it cannot change hardware volume.
private final class DragOnlyVolumeTouchSurface: UIControl {
 var began: (() -> Bool)?
 var moved: ((CGFloat) -> Void)?
 var finished: (() -> Void)?
 var adjusted: ((Float) -> Void)?
 private var origin: CGPoint?
 private var dragging = false
 override func beginTracking(_ touch: UITouch, with event: UIEvent?) -> Bool {
  guard (event?.allTouches?.count ?? 1) == 1, began?() == true else { return false }
  origin=touch.location(in:self);dragging=false;return true
 }
 override func continueTracking(_ touch: UITouch, with event: UIEvent?) -> Bool {
  guard (event?.allTouches?.count ?? 1) == 1 else { reset();return false }
  update(touch);return true
 }
 private func update(_ touch: UITouch) {
  guard let origin else { return }
  let point=touch.location(in:self),dx=point.x-origin.x,dy=point.y-origin.y
  if !dragging { guard abs(dx)>=6,abs(dx)>abs(dy) else { return };dragging=true }
  moved?(dx)
 }
 override func endTracking(_ touch: UITouch?, with event: UIEvent?) {
  if let touch,(event?.allTouches?.count ?? 1)<=1 { update(touch) };reset()
 }
 override func cancelTracking(with event: UIEvent?) { reset() }
 func reset() { guard origin != nil else { return };origin=nil;dragging=false;finished?() }
 override func accessibilityIncrement() { adjusted?(0.05) }
 override func accessibilityDecrement() { adjusted?(-0.05) }
}

// MPVolumeView owns system-volume writes and route-specific behavior. The app
// writes only after a user drag/accessibility adjustment. Mounting never writes.
final class SdaSystemVolumeView: ExpoView {
 private let volumeView = CenteredSystemVolumeView(frame: .zero)
 private let touchSurface = DragOnlyVolumeTouchSurface(frame: .zero)
 private var startVolume: Float = 0
 private let session = AVAudioSession.sharedInstance()
 private var observation: NSKeyValueObservation?
 private var observers: [NSObjectProtocol] = []
 private var lastValue: Float?
 let onChange = EventDispatcher()
 let onTracking = EventDispatcher()
 var activeColor = UIColor(white: 0.79, alpha: 1) { didSet { updateAppearance() } }
 var inactiveColor = UIColor(white: 1, alpha: 0.24) { didSet { updateAppearance() } }

 required init(appContext: AppContext? = nil) {
  super.init(appContext: appContext)
  backgroundColor = .clear
  volumeView.backgroundColor = .clear
  volumeView.showsRouteButton = false
  volumeView.showsVolumeSlider = true
  volumeView.isUserInteractionEnabled = false
  volumeView.accessibilityElementsHidden = true
  addSubview(volumeView)
  addSubview(touchSurface)
  touchSurface.isMultipleTouchEnabled = true
  touchSurface.isExclusiveTouch = true
  touchSurface.isAccessibilityElement = true
  touchSurface.accessibilityLabel = "媒体音量，左右滑动调整"
  touchSurface.accessibilityHint = "点击只放大音量条，不改变音量"
  touchSurface.accessibilityTraits = .adjustable
  touchSurface.accessibilityIdentifier = "sda.player-volume.drag-only"
  touchSurface.began = { [weak self] in
   guard let self, let slider=self.systemSlider,slider.isEnabled else { return false }
   self.startVolume=self.session.outputVolume;self.setTracking(true);return true
  }
  touchSurface.moved = { [weak self] dx in
   guard let self,self.bounds.width>0 else { return }
   self.writeUserVolume(self.startVolume+Float(dx/self.bounds.width))
  }
  touchSurface.finished = { [weak self] in self?.setTracking(false) }
  touchSurface.adjusted = { [weak self] delta in guard let self else { return };self.writeUserVolume(self.session.outputVolume+delta) }
  updateAppearance()
 }
 override func layoutSubviews() {
  super.layoutSubviews()
  if touchSurface.bounds.size != bounds.size { touchSurface.reset() }
  // Setting frame on a transformed view distorts the next layout/rotation.
  volumeView.bounds=CGRect(origin:.zero,size:bounds.size)
  volumeView.center=CGPoint(x:bounds.midX,y:bounds.midY)
  touchSurface.frame=bounds
 }
 override func didMoveToWindow() {
  super.didMoveToWindow()
  stopObserving()
  guard window != nil else { touchSurface.reset();return }
  observation = session.observe(\.outputVolume, options:[.new]) { [weak self] _, _ in
   DispatchQueue.main.async { self?.reportVolume() }
  }
  for name in [AVAudioSession.routeChangeNotification, UIApplication.didBecomeActiveNotification] {
   observers.append(NotificationCenter.default.addObserver(forName:name,object:nil,queue:.main) { [weak self] _ in self?.touchSurface.reset();self?.reportVolume() })
  }
  observers.append(NotificationCenter.default.addObserver(forName:UIApplication.willResignActiveNotification,object:nil,queue:.main) { [weak self] _ in self?.touchSurface.reset() })
  DispatchQueue.main.async { [weak self] in self?.reportVolume() }
 }
 private func reportVolume() {
  guard window != nil else { return }
  let value = min(1, max(0, session.outputVolume))
  touchSurface.accessibilityValue="\(Int((value*100).rounded()))%"
  guard lastValue != value else { return }
  lastValue = value
  onChange(["value":Double(value)])
 }
 private func stopObserving() {
  observation?.invalidate(); observation = nil
  for observer in observers { NotificationCenter.default.removeObserver(observer) }
  observers.removeAll(); lastValue = nil
 }
 deinit { stopObserving() }
 private var systemSlider: UISlider? {
  // Public UISlider APIs only; MPVolumeView continues to own routing and writes.
  func find(_ view: UIView) -> UISlider? { if let slider=view as? UISlider { return slider };return view.subviews.lazy.compactMap { find($0) }.first }
  return find(volumeView)
 }
 private func writeUserVolume(_ value: Float) {
  guard value.isFinite,let slider=systemSlider,slider.isEnabled else { return }
  let next=min(slider.maximumValue,max(slider.minimumValue,value))
  guard abs(slider.value-next)>0.0001 else { return }
  slider.setValue(next,animated:false);slider.sendActions(for:.valueChanged)
 }
 private func setTracking(_ active: Bool) {
  onTracking(["active":active])
  UIView.animate(withDuration:active ? 0.16:0.22,delay:0,options:[.beginFromCurrentState,.allowUserInteraction,.curveEaseOut]) {
   self.volumeView.transform=CGAffineTransform(scaleX:1,y:active ? 1.8:1)
  }
 }
 private func trackImage(_ color: UIColor) -> UIImage {
  let image = UIGraphicsImageRenderer(size:CGSize(width:8,height:5)).image { _ in
   color.setFill(); UIBezierPath(roundedRect:CGRect(x:0,y:0,width:8,height:5),cornerRadius:2.5).fill()
  }
  return image.resizableImage(withCapInsets:UIEdgeInsets(top:2,left:3,bottom:2,right:3))
 }
 private func updateAppearance() {
  let thumb = UIGraphicsImageRenderer(size:CGSize(width:12,height:12)).image { _ in }
  for state: UIControl.State in [.normal, .highlighted, .disabled] {
   volumeView.setMinimumVolumeSliderImage(trackImage(activeColor),for:state)
   volumeView.setMaximumVolumeSliderImage(trackImage(inactiveColor),for:state)
   volumeView.setVolumeThumbImage(thumb,for:state)
  }
 }
 static func color(_ argb: Int) -> UIColor {
  let value = UInt32(truncatingIfNeeded:argb)
  return UIColor(red:CGFloat((value >> 16) & 255)/255,green:CGFloat((value >> 8) & 255)/255,blue:CGFloat(value & 255)/255,alpha:CGFloat(value >> 24)/255)
 }
}

public final class SdaSystemVolumeModule: Module {
 public func definition() -> ModuleDefinition {
  Name("SdaSystemVolume")
  View(SdaSystemVolumeView.self) {
   Events("onChange", "onTracking")
   Prop("activeColorArgb") { (view: SdaSystemVolumeView, value: Int) in view.activeColor = SdaSystemVolumeView.color(value) }
   Prop("inactiveColorArgb") { (view: SdaSystemVolumeView, value: Int) in view.inactiveColor = SdaSystemVolumeView.color(value) }
  }
 }
}
