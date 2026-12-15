package art.capycanvas.gpu

import android.app.ActivityManager
import android.content.Context
import android.os.Looper

internal object SystemMemory {
    @Volatile private var activities: ActivityManager? = null

    fun attach(context: Context) {
        activities = context.applicationContext.getSystemService(ActivityManager::class.java)
    }

    @JvmStatic fun sample(): LongArray? {
        val activities = activities ?: return null
        if (Looper.getMainLooper().isCurrentThread) return null
        val info = ActivityManager.MemoryInfo().also(activities::getMemoryInfo)
        return longArrayOf(info.totalMem, info.availMem, info.threshold, if (info.lowMemory) 1 else 0)
    }
}
