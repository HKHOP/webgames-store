package com.hkhop.webgamesstore

import android.content.ContentProvider
import android.content.ContentValues
import android.content.UriMatcher
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException

/**
 * Serves downloaded update APKs to the system installer. Android requires a
 * `content://` URI for that (a raw `file://` URI is rejected), and this
 * framework-only provider avoids an AndroidX dependency just for updates.
 * Authority: `<applicationId>.updates`, paths are single APK file names
 * under the updates folders.
 */
class UpdateFileProvider : ContentProvider() {
  private val matcher = UriMatcher(UriMatcher.NO_MATCH)

  override fun onCreate(): Boolean {
    val authority = "${requireContext().packageName}.updates"
    matcher.addURI(authority, "*", 1)
    return true
  }

  private fun roots(): List<File> {
    val ctx = requireContext()
    return listOf(File(ctx.cacheDir, "updates"), File(ctx.filesDir, "updates"))
  }

  private fun fileFor(uri: Uri): File {
    val name = uri.lastPathSegment?.trimStart('/') ?: throw FileNotFoundException(uri.toString())
    // Single file names only — never escape the updates folders.
    val safe = File(name).name
    for (root in roots()) {
      val file = File(root, safe)
      if (file.isFile) return file
    }
    throw FileNotFoundException(uri.toString())
  }

  override fun getType(uri: Uri): String = "application/vnd.android.package-archive"

  override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
    if (mode != "r") throw FileNotFoundException("Read-only: $uri")
    val file = fileFor(uri)
    return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
  }

  override fun query(
      uri: Uri,
      projection: Array<out String>?,
      selection: String?,
      selectionArgs: Array<out String>?,
      sortOrder: String?,
  ): Cursor? = null

  override fun insert(uri: Uri, values: ContentValues?): Uri? = null

  override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0

  override fun update(
      uri: Uri,
      values: ContentValues?,
      selection: String?,
      selectionArgs: Array<out String>?,
  ): Int = 0

  companion object {
    fun uriFor(context: android.content.Context, file: File): Uri =
        Uri.parse("content://${context.packageName}.updates/${file.name}")
  }
}
