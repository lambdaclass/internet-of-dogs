package com.internetofdogs

import android.net.Uri
import com.facebook.react.bridge.Arguments
import com.facebook.react.bridge.Promise
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.bridge.ReactContextBaseJavaModule
import com.facebook.react.bridge.ReactMethod

/** `NativeModules.PhotoOrientation`, for `src/api/photoPicker.ts`. */
class PhotoOrientationModule(reactContext: ReactApplicationContext) :
    ReactContextBaseJavaModule(reactContext) {

  override fun getName(): String = NAME

  /** Resolves with `{uri, base64}` of the upright copy, or `null` when none is needed. */
  @ReactMethod
  fun normalize(uri: String, promise: Promise) {
    try {
      val upright = PhotoOrientation.normalize(reactApplicationContext, Uri.parse(uri))
      promise.resolve(
          upright?.let {
            Arguments.createMap().apply {
              putString("uri", it.uri.toString())
              putString("base64", it.base64)
            }
          }
      )
    } catch (error: Exception) {
      promise.reject("photo_orientation", error)
    } catch (error: OutOfMemoryError) {
      promise.reject("photo_orientation", error)
    }
  }

  companion object {
    const val NAME = "PhotoOrientation"
  }
}
