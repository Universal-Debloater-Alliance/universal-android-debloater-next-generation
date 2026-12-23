import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.util.Base64
import java.io.ByteArrayOutputStream
import java.io.FileDescriptor
import java.io.FileOutputStream
import java.io.PrintStream
import kotlin.concurrent.thread
import kotlin.system.exitProcess

/** Prints `package<tab>name<tab>base64 PNG` per system app, then `done`. */
object UadHelper {
    private val whitespace = Regex("\\s+")

    @JvmStatic
    fun main(args: Array<String>) {
        // A stalled Android service can block the main thread.
        thread(isDaemon = true) {
            Thread.sleep(60_000)
            Runtime.getRuntime().halt(1)
        }
        val iconSize = args.firstOrNull()?.toInt()
        val packages = systemContext().packageManager
        PrintStream(FileOutputStream(FileDescriptor.out).buffered(), false, "UTF-8").use { out ->
            for (app in packages.getInstalledApplications(PackageManager.MATCH_UNINSTALLED_PACKAGES)) {
                if (app.flags and ApplicationInfo.FLAG_SYSTEM == 0) continue
                val name = runCatching { name(app, packages) }.getOrNull().orEmpty()
                val icon = runCatching { iconSize?.let { icon(app, packages, it) } }.getOrNull().orEmpty()
                out.print("${app.packageName}\t$name\t$icon\n")
            }
            out.print("done\n")
        }
        // Android's own threads would keep the process alive.
        exitProcess(0)
    }

    /** `loadLabel` returns the package or class name for apps without a name. */
    private fun name(
        app: ApplicationInfo,
        packages: PackageManager,
    ): String? =
        app
            .loadLabel(packages)
            .toString()
            .replace(whitespace, " ")
            .takeUnless { it == app.packageName || it == app.name }

    private fun icon(
        app: ApplicationInfo,
        packages: PackageManager,
        size: Int,
    ): String? {
        if (app.icon == 0) return null
        val drawable = app.loadIcon(packages)
        val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        try {
            drawable.setBounds(0, 0, size, size)
            drawable.draw(Canvas(bitmap))
            val png = ByteArrayOutputStream()
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, png)
            return Base64.encodeToString(png.toByteArray(), Base64.NO_WRAP)
        } finally {
            bitmap.recycle()
        }
    }

    private fun systemContext(): Context {
        @Suppress("DEPRECATION")
        Looper.prepareMainLooper()
        val activityThread = Class.forName("android.app.ActivityThread")
        val thread = activityThread.getMethod("systemMain").invoke(null)
        return activityThread.getMethod("getSystemContext").invoke(thread) as Context
    }
}
