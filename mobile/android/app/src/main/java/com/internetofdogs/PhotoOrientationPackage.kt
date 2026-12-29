package com.internetofdogs

import com.facebook.react.BaseReactPackage
import com.facebook.react.bridge.NativeModule
import com.facebook.react.bridge.ReactApplicationContext
import com.facebook.react.module.model.ReactModuleInfo
import com.facebook.react.module.model.ReactModuleInfoProvider

class PhotoOrientationPackage : BaseReactPackage() {

  override fun getModule(name: String, reactContext: ReactApplicationContext): NativeModule? =
      if (name == PhotoOrientationModule.NAME) PhotoOrientationModule(reactContext) else null

  override fun getReactModuleInfoProvider() = ReactModuleInfoProvider {
    mapOf(
        PhotoOrientationModule.NAME to
            ReactModuleInfo(
                name = PhotoOrientationModule.NAME,
                className = PhotoOrientationModule::class.java.name,
                canOverrideExistingModule = false,
                needsEagerInit = false,
                isCxxModule = false,
                // No codegen: React Native's interop layer calls it.
                isTurboModule = false,
            )
    )
  }
}
