package app.sda.mobile.sda

import android.content.Context
import android.graphics.Matrix
import android.graphics.RenderEffect
import android.graphics.SurfaceTexture
import android.graphics.Shader
import android.media.MediaPlayer
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import com.facebook.react.bridge.LifecycleEventListener
import com.facebook.react.bridge.ReactContext
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import java.io.File
import java.io.RandomAccessFile
import java.util.concurrent.Executors

class SdaMotionArtworkModule: Module() {
 override fun definition()=ModuleDefinition {
  Name("SdaMotionArtwork")
  AsyncFunction("hasMotionArtwork") {uri:String->
   val parsed=Uri.parse(uri)
   if(parsed.scheme!="file" || parsed.path==null)false else try{RandomAccessFile(File(parsed.path!!),"r").use{MotionArtworkRange.find(it)!=null}}catch(_:Exception){false}
  }
  AsyncFunction("motionArtworkInfo") {uri:String->
   val parsed=Uri.parse(uri)
   if(parsed.scheme!="file" || parsed.path==null)mapOf<String,Any>("present" to false)else try{
    RandomAccessFile(File(parsed.path!!),"r").use{file->
     val range=MotionArtworkRange.find(file)
     if(range==null)mapOf<String,Any>("present" to false)else{
      val reader=MediaMetadataRetriever()
      try{
       reader.setDataSource(file.fd,range.offset,range.length)
       val width=reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
       val height=reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
       val rotation=reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0
       mapOf<String,Any>("present" to true,"width" to if(rotation%180!=0)height else width,"height" to if(rotation%180!=0)width else height)
      }catch(_:Exception){mapOf<String,Any>("present" to true)}finally{reader.release()}
     }
    }
   }catch(_:Exception){mapOf<String,Any>("present" to false)}
  }
  View(SdaMotionArtworkView::class) {
   Events("onStatus")
   Prop("sourceUri") {view:SdaMotionArtworkView,value:String->view.updateSource(value)}
   Prop("active") {view:SdaMotionArtworkView,value:Boolean->view.updateActive(value)}
   Prop("presented") {view:SdaMotionArtworkView,value:Boolean->view.updatePresented(value)}
   Prop("blurred") {view:SdaMotionArtworkView,value:Boolean->view.updateBlurred(value)}
   Prop("bottomExtension") {view:SdaMotionArtworkView,value:Boolean->view.updateBottomExtension(value)}
  }
 }
}

class SdaMotionArtworkView(context: Context,appContext: AppContext): ExpoView(context,appContext),TextureView.SurfaceTextureListener,LifecycleEventListener {
 override val shouldUseAndroidLayout=true
 private val onStatus by EventDispatcher()
 private val react=appContext.reactContext as? ReactContext
 private val main=Handler(Looper.getMainLooper())
 private val texture=TextureView(context)
 private var source=""
 private var active=false
 private var presented=false
 private var prepared=false
 private var blurred=false
 private var bottomExtension=false
 private var foreground=true
 @Volatile private var generation=0
 private var starting=false
 private var player:MediaPlayer?=null
 private var surface:Surface?=null
 private var videoWidth=0
 private var videoHeight=0
 init {addView(texture,ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT,ViewGroup.LayoutParams.MATCH_PARENT));texture.surfaceTextureListener=this;texture.isOpaque=false;isClickable=false;clipChildren=true}
 fun updateSource(value:String){if(source!=value){source=value;stop();startIfNeeded()}}
 fun updateActive(value:Boolean){active=value;if(value)startIfNeeded()else pause()}
 fun updatePresented(value:Boolean){if(presented==value)return;presented=value;if(value)startIfNeeded()else rewind()}
 fun updateBlurred(value:Boolean){blurred=value;updatePaint()}
 fun updateBottomExtension(value:Boolean){bottomExtension=value;updatePaint();crop()}
 private fun updatePaint(){
  val extended=blurred && bottomExtension
  texture.setLayerPaint(null)
  if(android.os.Build.VERSION.SDK_INT>=31){val effect=if(blurred)RenderEffect.createBlurEffect(36f,36f,if(extended)Shader.TileMode.CLAMP else Shader.TileMode.DECAL)else null;texture.setRenderEffect(effect)}
 }
 override fun onAttachedToWindow(){super.onAttachedToWindow();react?.addLifecycleEventListener(this);startIfNeeded()}
 override fun onDetachedFromWindow(){react?.removeLifecycleEventListener(this);pause();super.onDetachedFromWindow()}
 override fun onWindowVisibilityChanged(visibility:Int){super.onWindowVisibilityChanged(visibility);if(visibility==View.VISIBLE)startIfNeeded()else pause()}
 override fun onHostResume(){foreground=true;startIfNeeded()}
 override fun onHostPause(){foreground=false;pause()}
 override fun onHostDestroy(){foreground=false;stop()}
 private fun crop(){
  if(videoWidth<=0 || videoHeight<=0 || texture.width<=0 || texture.height<=0)return
  if(blurred && bottomExtension){texture.setTransform(Matrix().apply{setScale(1f,1f/.28f,0f,texture.height.toFloat())});return}
  val ratio=videoWidth.toFloat()/videoHeight;val viewport=texture.width.toFloat()/texture.height
  val matrix=Matrix();matrix.setScale(if(ratio>viewport)ratio/viewport else 1f,if(ratio<viewport)viewport/ratio else 1f,texture.width/2f,texture.height/2f);texture.setTransform(matrix)
 }
 private fun startIfNeeded(){
  if(player!=null){resume();return}
  if(!foreground || !isAttachedToWindow || windowVisibility!=View.VISIBLE || !texture.isAvailable || starting)return
  val uri=Uri.parse(source);if(uri.scheme!="file")return
  val path=uri.path ?: return;val token=generation;val current=source;starting=true
  reader.execute{
   if(generation!=token)return@execute
   val range=try{RandomAccessFile(File(path),"r").use{MotionArtworkRange.find(it)}}catch(_:Exception){null}
   main.post{
    if(generation!=token)return@post
    starting=false
    if(!foreground || !isAttachedToWindow || !texture.isAvailable)return@post
    if(range==null){onStatus(mapOf("uri" to current,"ready" to false,"unavailable" to true));return@post}
    try{
     val output=Surface(texture.surfaceTexture);surface=output
     val next=MediaPlayer();player=next
     next.setSurface(output);next.setVolume(0f,0f);next.isLooping=true
     RandomAccessFile(File(path),"r").use{file->next.setDataSource(file.fd,range.offset,range.length)}
     next.setOnVideoSizeChangedListener{_,w,h->if(generation==token){videoWidth=w;videoHeight=h;crop()}}
     next.setOnPreparedListener{if(generation==token){prepared=true;crop();if(foreground)it.start()}}
     next.setOnInfoListener{_,what,_->if(generation==token && what==MediaPlayer.MEDIA_INFO_VIDEO_RENDERING_START){onStatus(mapOf("uri" to current,"ready" to true));if(!active || !presented)pause()};false}
     next.setOnSeekCompleteListener{if(generation==token)resume()}
     next.setOnErrorListener{_,_,_->if(generation==token){stop();onStatus(mapOf("uri" to current,"ready" to false,"unavailable" to true))};true}
     next.prepareAsync()
    }catch(_:Exception){stop();onStatus(mapOf("uri" to current,"ready" to false,"unavailable" to true))}
   }
  }
 }
 private fun canPlayArtwork()=active && presented && foreground && isAttachedToWindow && windowVisibility==View.VISIBLE && prepared
 private fun resume(){if(canPlayArtwork())player?.start()}
 private fun rewind(){pause();if(prepared)player?.seekTo(0)}
 private fun stop(){generation++;starting=false;pause();prepared=false;player?.setOnPreparedListener(null);player?.setOnErrorListener(null);player?.setOnInfoListener(null);player?.setOnSeekCompleteListener(null);player?.setOnVideoSizeChangedListener(null);player?.release();player=null;surface?.release();surface=null;videoWidth=0;videoHeight=0}
 private fun pause(){if(prepared)try{player?.pause()}catch(_:IllegalStateException){}}
 override fun onSurfaceTextureAvailable(surface:SurfaceTexture,width:Int,height:Int){startIfNeeded()}
 override fun onSurfaceTextureSizeChanged(surface:SurfaceTexture,width:Int,height:Int){crop()}
 override fun onSurfaceTextureDestroyed(surface:SurfaceTexture):Boolean{stop();return true}
 override fun onSurfaceTextureUpdated(surface:SurfaceTexture){}
 companion object{private val reader=Executors.newSingleThreadExecutor{r->Thread(r,"SDA-motion-artwork").apply{isDaemon=true}}}
}
