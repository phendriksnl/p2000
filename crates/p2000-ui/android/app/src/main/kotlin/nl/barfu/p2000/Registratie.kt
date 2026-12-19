package nl.barfu.p2000

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/** Schrijft het device-token weg voor de app-UI en meldt het (met het bewaarde filter) aan bij de server. */
object Registratie {
    private const val SERVER = "https://p2000.barfu.nl"

    fun stuur(context: Context, token: String) {
        android.util.Log.i("p2000", "FCM-token: $token")
        // Token wegschrijven zodat de egui-app het pushfilter kan bijwerken (zie app.rs: android_files_dir).
        runCatching { File(context.filesDir, "fcm_token.txt").writeText(token) }
        thread {
            try {
                val body = leesFilter(context).put("token", token).toString()
                val c = URL("$SERVER/api/fcm/aanmelden").openConnection() as HttpURLConnection
                c.connectTimeout = 10000
                c.readTimeout = 10000
                c.requestMethod = "POST"
                c.doOutput = true
                c.setRequestProperty("Content-Type", "application/json")
                c.outputStream.use { it.write(body.toByteArray()) }
                c.responseCode
                c.disconnect()
            } catch (_: Exception) {
            }
        }
    }

    /** Het door de app bewaarde pushfilter (push_filter.json); anders het standaardfilter. */
    private fun leesFilter(context: Context): JSONObject {
        val f = File(context.filesDir, "push_filter.json")
        if (f.exists()) {
            runCatching {
                val j = JSONObject(f.readText())
                return JSONObject()
                    .put("regios", j.optJSONArray("regios") ?: JSONArray())
                    .put("disciplines", j.optJSONArray("disciplines") ?: JSONArray())
                    .put("prio", j.optInt("prio", 3))
                    .put("tekst", j.optString("tekst", ""))
                    .put("capcodes", j.optJSONArray("capcodes") ?: JSONArray())
                    .put("opschaling", j.optBoolean("opschaling", true))
            }
        }
        // Standaard: Fryslân (regio 2), alle disciplines, alle prio's, altijd bij grote inzet.
        return JSONObject()
            .put("regios", JSONArray(listOf(2)))
            .put("disciplines", JSONArray())
            .put("prio", 3)
            .put("tekst", "")
            .put("capcodes", JSONArray())
            .put("opschaling", true)
    }
}
