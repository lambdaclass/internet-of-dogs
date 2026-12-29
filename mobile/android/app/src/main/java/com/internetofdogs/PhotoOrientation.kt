package com.internetofdogs

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.util.Base64
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException

/**
 * Turns the pixels of a photo as its EXIF orientation says. `react-native-image-picker` keeps the
 * orientation of a photo as metadata, and the backend drops all metadata.
 */
object PhotoOrientation {
  private const val JPEG_QUALITY = 85

  class UprightPhoto(val uri: Uri, val base64: String)

  /**
   * An upright JPEG copy of the photo, without EXIF, in a temporary file of the app; `null` when
   * the photo is upright as it is.
   */
  @Throws(IOException::class)
  fun normalize(context: Context, uri: Uri): UprightPhoto? {
    val resolver = context.contentResolver
    fun open() = resolver.openInputStream(uri) ?: throw IOException("Could not open the photo")

    val orientation =
        open().use {
          ExifInterface(it)
              .getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_UNDEFINED)
        }
    val matrix = uprightMatrix(orientation) ?: return null

    val saved =
        open().use { BitmapFactory.decodeStream(it) } ?: throw IOException("Could not decode the photo")
    val jpeg = ByteArrayOutputStream()
    try {
      val upright = Bitmap.createBitmap(saved, 0, 0, saved.width, saved.height, matrix, true)
      try {
        if (!upright.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, jpeg)) {
          throw IOException("Could not encode the photo")
        }
      } finally {
        upright.recycle()
      }
    } finally {
      saved.recycle()
    }

    val bytes = jpeg.toByteArray()
    val file = File.createTempFile("upright_photo_", ".jpg", context.cacheDir)
    file.writeBytes(bytes)
    return UprightPhoto(Uri.fromFile(file), Base64.encodeToString(bytes, Base64.NO_WRAP))
  }

  /** From the saved pixels to the upright ones; `null` when they are the same. */
  private fun uprightMatrix(orientation: Int): Matrix? {
    val matrix = Matrix()
    when (orientation) {
      ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.setScale(-1f, 1f)
      ExifInterface.ORIENTATION_ROTATE_180 -> matrix.setRotate(180f)
      ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.setScale(1f, -1f)
      ExifInterface.ORIENTATION_TRANSPOSE -> {
        matrix.setRotate(90f)
        matrix.postScale(-1f, 1f)
      }
      ExifInterface.ORIENTATION_ROTATE_90 -> matrix.setRotate(90f)
      ExifInterface.ORIENTATION_TRANSVERSE -> {
        matrix.setRotate(270f)
        matrix.postScale(-1f, 1f)
      }
      ExifInterface.ORIENTATION_ROTATE_270 -> matrix.setRotate(270f)
      else -> return null
    }
    return matrix
  }
}
