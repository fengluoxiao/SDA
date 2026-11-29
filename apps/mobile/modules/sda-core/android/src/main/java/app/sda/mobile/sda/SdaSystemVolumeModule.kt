package app.sda.mobile.sda

import android.content.Context
import android.animation.ValueAnimator
import android.database.ContentObserver
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.drawable.ColorDrawable
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.View
import android.view.MotionEvent
import android.view.animation.DecelerateInterpolator
import android.widget.SeekBar
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView

class SdaSystemVolumeModule : Module() {
 override fun definition() = ModuleDefinition {
  Name("SdaSystemVolume")
  View(SdaSystemVolumeView::class) {
   Events("onChange", "onTracking")
   Prop("activeColorArgb") { view: SdaSystemVolumeView, color: Long -> view.slider.activeColor = color.toInt(); view.slider.invalidate() }
   Prop("inactiveColorArgb") { view: SdaSystemVolumeView, color: Long -> view.slider.inactiveColor = color.toInt(); view.slider.invalidate() }
  }
 }
}

class MediaVolumeSeekBar(context: Context) : SeekBar(context) {
 var activeColor = Color.rgb(201, 201, 206)
 var inactiveColor = Color.argb(61, 255, 255, 255)
 private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
 private val track = RectF()
 var onUserProgress: ((Int) -> Unit)? = null
 var onTouchTracking: ((Boolean) -> Unit)? = null
 private var originX = 0f
 private var originY = 0f
 private var startProgress = 0
 private var touching = false
 private var dragging = false
 private var expansion = 1f
 private var animator: ValueAnimator? = null
 init {
  setPadding(0, 0, 0, 0)
  thumb = ColorDrawable(Color.TRANSPARENT)
  splitTrack = false
  contentDescription = "媒体音量"
 }
 private fun animateTrack(active: Boolean) {
  animator?.cancel()
  animator = ValueAnimator.ofFloat(expansion, if (active) 1.8f else 1f).apply {
   duration = if (active) 160L else 220L
   interpolator = DecelerateInterpolator()
   addUpdateListener { expansion = it.animatedValue as Float; invalidate() }
   start()
  }
 }
 private fun updateDrag(event: MotionEvent) {
  if (!touching || width <= 0) return
  val dx = event.x - originX
  val dy = event.y - originY
  if (!dragging) {
   if (kotlin.math.abs(dx) < 6 * resources.displayMetrics.density || kotlin.math.abs(dx) <= kotlin.math.abs(dy)) return
   dragging = true
  }
  val direction = if (layoutDirection == View.LAYOUT_DIRECTION_RTL) -1 else 1
  val next = kotlin.math.round(startProgress + direction * dx / width * max).toInt().coerceIn(0, max)
  if (next != progress) { progress = next; onUserProgress?.invoke(next) }
 }
 fun cancelTouch() {
  if (!touching) return
  touching = false; dragging = false; isPressed = false
  parent?.requestDisallowInterceptTouchEvent(false)
  onTouchTracking?.invoke(false); animateTrack(false)
 }
 override fun onTouchEvent(event: MotionEvent): Boolean {
  if (!isEnabled) { cancelTouch(); return false }
  when (event.actionMasked) {
   MotionEvent.ACTION_DOWN -> {
    originX = event.x; originY = event.y; startProgress = progress
    touching = true; dragging = false; isPressed = true
    parent?.requestDisallowInterceptTouchEvent(true)
    onTouchTracking?.invoke(true); animateTrack(true)
   }
   MotionEvent.ACTION_MOVE -> if (event.pointerCount == 1) updateDrag(event) else cancelTouch()
   MotionEvent.ACTION_UP -> { if (event.pointerCount == 1) updateDrag(event); cancelTouch() }
   MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> cancelTouch()
  }
  // SeekBar's default ACTION_DOWN/ACTION_UP handling jumps to the tap position.
  // Keyboard and accessibility adjustment continue through its normal APIs.
  return true
 }
 override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
  if (w != oldw || h != oldh) cancelTouch()
  super.onSizeChanged(w, h, oldw, oldh)
 }
 override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
  if (!hasWindowFocus) cancelTouch()
  super.onWindowFocusChanged(hasWindowFocus)
 }
 override fun onDetachedFromWindow() { cancelTouch(); animator?.cancel(); expansion = 1f; super.onDetachedFromWindow() }
 override fun onDraw(canvas: Canvas) {
  val thickness = 5 * resources.displayMetrics.density * expansion
  val top = (height - thickness) / 2
  track.set(0f, top, width.toFloat(), top + thickness)
  paint.color = inactiveColor
  canvas.drawRoundRect(track, thickness / 2, thickness / 2, paint)
  if (max <= 0 || progress <= 0) return
  val fraction = progress.toFloat() / max
  if (layoutDirection == View.LAYOUT_DIRECTION_RTL) track.left = width * (1 - fraction) else track.right = width * fraction
  paint.color = activeColor
  canvas.drawRoundRect(track, thickness / 2, thickness / 2, paint)
 }
}

class SdaSystemVolumeView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
 override val shouldUseAndroidLayout = true
 val slider = MediaVolumeSeekBar(context)
 private val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
 private val main = Handler(Looper.getMainLooper())
 private val onChange by EventDispatcher()
 private val onTracking by EventDispatcher()
 private var observing = false
 private var minimum = 0
 private var lastVolume: Int? = null
 private var lastMaximum: Int? = null
 private val observer = object : ContentObserver(main) { override fun onChange(selfChange: Boolean) = refresh() }
 private val devices = object : AudioDeviceCallback() {
  override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>) = refresh()
  override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>) = refresh()
 }
 init {
  addView(slider, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
  slider.onUserProgress = { writeUserVolume(it) }
  slider.onTouchTracking = { onTracking(mapOf("active" to it)) }
  slider.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
   override fun onProgressChanged(seekBar: SeekBar, progress: Int, fromUser: Boolean) {
    if (!fromUser || !slider.isEnabled) return
    // System volume is written only for a user's interaction, never on mount,
    // configuration changes, observer notifications, or route restoration.
    writeUserVolume(progress)
   }
   override fun onStartTrackingTouch(seekBar: SeekBar) { parent?.requestDisallowInterceptTouchEvent(true); onTracking(mapOf("active" to true)) }
   override fun onStopTrackingTouch(seekBar: SeekBar) { parent?.requestDisallowInterceptTouchEvent(false); onTracking(mapOf("active" to false)); refresh() }
  })
 }
 private fun writeUserVolume(progress: Int) {
  if (!slider.isEnabled) return
  runCatching { audio.setStreamVolume(AudioManager.STREAM_MUSIC, minimum + progress, 0) }
  refresh()
 }
 override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
  super.onLayout(changed, left, top, right, bottom)
  slider.layout(0, 0, right - left, bottom - top)
 }
 override fun onAttachedToWindow() { super.onAttachedToWindow(); updateObservation() }
 override fun onDetachedFromWindow() { slider.cancelTouch(); stopObserving(); super.onDetachedFromWindow() }
 override fun onWindowVisibilityChanged(visibility: Int) { super.onWindowVisibilityChanged(visibility); updateObservation() }
 private fun updateObservation() {
  if (!isAttachedToWindow || windowVisibility != View.VISIBLE) { slider.cancelTouch(); stopObserving(); return }
  if (!observing) {
   context.contentResolver.registerContentObserver(Settings.System.CONTENT_URI, true, observer)
   audio.registerAudioDeviceCallback(devices, main)
   observing = true
  }
  refresh()
 }
 private fun stopObserving() {
  if (observing) { context.contentResolver.unregisterContentObserver(observer); audio.unregisterAudioDeviceCallback(devices) }
  observing = false; lastVolume = null; lastMaximum = null
 }
 private fun refresh() {
  if (!isAttachedToWindow || windowVisibility != View.VISIBLE) return
  val maximum = audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)
  minimum = if (Build.VERSION.SDK_INT >= 28) audio.getStreamMinVolume(AudioManager.STREAM_MUSIC) else 0
  val volume = audio.getStreamVolume(AudioManager.STREAM_MUSIC).coerceIn(minimum, maximum.coerceAtLeast(minimum))
  slider.isEnabled = !audio.isVolumeFixed && maximum > minimum
  slider.max = (maximum - minimum).coerceAtLeast(0)
  slider.progress = volume - minimum
  if (volume != lastVolume || maximum != lastMaximum) {
   lastVolume = volume; lastMaximum = maximum
   onChange(mapOf("value" to if (maximum > minimum) (volume - minimum).toDouble() / (maximum - minimum) else 0.0))
  }
 }
}
