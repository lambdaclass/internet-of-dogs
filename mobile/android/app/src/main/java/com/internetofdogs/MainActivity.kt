package com.internetofdogs

import android.os.Bundle
import com.facebook.react.ReactActivity
import com.facebook.react.ReactActivityDelegate
import com.facebook.react.defaults.DefaultReactActivityDelegate
import com.swmansion.rnscreens.fragment.restoration.RNScreensFragmentFactory
import expo.modules.ReactActivityDelegateWrapper

class MainActivity : ReactActivity() {

  /**
   * react-native-screens: its fragments cannot be restored after Android recreates the activity,
   * so this factory discards them (the app starts on the map again) instead of crashing.
   */
  override fun onCreate(savedInstanceState: Bundle?) {
    supportFragmentManager.fragmentFactory = RNScreensFragmentFactory()
    super.onCreate(savedInstanceState)
  }

  /**
   * Returns the name of the main component registered from JavaScript. This is used to schedule
   * rendering of the component.
   */
  override fun getMainComponentName(): String = "InternetOfDogs"

  /**
   * Returns the instance of the [ReactActivityDelegate], wrapped so that the Expo modules follow the
   * activity: expo-notifications reads the notification that opened it.
   */
  override fun createReactActivityDelegate(): ReactActivityDelegate =
      ReactActivityDelegateWrapper(this, DefaultReactActivityDelegate(this, mainComponentName))
}
