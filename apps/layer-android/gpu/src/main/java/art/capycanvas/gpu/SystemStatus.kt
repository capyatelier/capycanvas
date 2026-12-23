package art.capycanvas.gpu

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Looper
import android.os.PowerManager
import android.text.format.DateFormat
import java.util.Date

internal object SystemStatus {
    @Volatile private var context: Context? = null

    fun attach(context: Context) {
        this.context = context.applicationContext
    }

    @JvmStatic fun clock(): String? {
        val context = context ?: return null
        if (Looper.getMainLooper().isCurrentThread) return null
        return DateFormat.getTimeFormat(context).format(Date())
    }

    @JvmStatic fun thermal(): Int =
        (context?.getSystemService(Context.POWER_SERVICE) as? PowerManager)?.currentThermalStatus ?: -1

    @JvmStatic fun battery(): IntArray? {
        val context = context ?: return null
        if (Looper.getMainLooper().isCurrentThread) return null
        val intent = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED)) ?: return null
        if (!intent.getBooleanExtra(BatteryManager.EXTRA_PRESENT, false)) return null
        return intArrayOf(
            intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1),
            intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1),
            intent.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN),
            if (intent.getBooleanExtra(BatteryManager.EXTRA_BATTERY_LOW, false)) 1 else 0,
        )
    }
}
