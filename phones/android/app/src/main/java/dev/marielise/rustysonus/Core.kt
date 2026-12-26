package dev.marielise.rustysonus

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

/** The Rust side: rooms, sound and settings. */
object Core {
    init {
        System.loadLibrary("rustysonus_phone")
    }

    @JvmStatic external fun open(context: Context, folder: String)
    @JvmStatic external fun ask(json: String)
    @JvmStatic external fun view(): String

    fun ask(what: String, vararg with: Pair<String, Any>) {
        val json = JSONObject().put("do", what)
        for ((key, value) in with) json.put(key, value)
        ask(json.toString())
    }

    fun read(): View = View.from(JSONObject(view()))
}

data class Friend(
    val id: String,
    val name: String,
    val connected: Boolean,
    val delay: Int,
    val health: String,
    val trouble: Boolean,
    val level: Float,
    val volume: Float,
    val muted: Boolean,
)

data class Beat(val on: Boolean, val ready: Boolean, val bpm: Int, val beats: Int)

data class Message(val from: String, val text: String, val mine: Boolean)

data class Room(
    val title: String,
    val invite: String,
    val connected: Boolean,
    val muted: Boolean,
    val listening: Boolean,
    val level: Float,
    val automatic: Boolean,
    val adjusted: List<String>,
    val notes: List<String>,
    val beat: Beat,
    val friends: List<Friend>,
    val chat: List<Message>,
)

data class Check(val say: String, val level: Float, val done: Boolean, val silent: Boolean, val speakers: Boolean)

data class View(
    val name: String = "",
    val error: String? = null,
    val offered: String? = null,
    val recent: List<String> = emptyList(),
    val check: Check? = null,
    val room: Room? = null,
) {
    companion object {
        fun from(j: JSONObject) = View(
            name = j.optString("name"),
            error = j.text("error"),
            offered = j.text("offered"),
            recent = j.optJSONArray("recent").texts(),
            check = j.optJSONObject("check")?.let { Check(it.getString("say"), it.getDouble("level").toFloat(), it.getBoolean("done"), it.getBoolean("silent"), it.getBoolean("speakers")) },
            room = j.optJSONObject("room")?.let(::room),
        )

        private fun room(j: JSONObject) = Room(
            title = j.getString("title"),
            invite = j.getString("invite"),
            connected = j.getBoolean("connected"),
            muted = j.getBoolean("muted"),
            listening = j.getBoolean("listening"),
            level = j.getDouble("level").toFloat(),
            automatic = j.getBoolean("automatic"),
            adjusted = j.optJSONArray("adjusted").texts(),
            notes = j.optJSONArray("notes").texts(),
            beat = j.getJSONObject("beat").let { Beat(it.getBoolean("on"), it.getBoolean("ready"), it.getInt("bpm"), it.getInt("beats")) },
            friends = j.getJSONArray("friends").objects().map {
                Friend(
                    id = it.getString("id"),
                    name = it.getString("name"),
                    connected = it.getBoolean("connected"),
                    delay = it.optDouble("delay_ms", 0.0).toInt(),
                    health = it.getString("health"),
                    trouble = it.getBoolean("trouble"),
                    level = it.getDouble("level").toFloat(),
                    volume = it.getDouble("volume").toFloat(),
                    muted = it.getBoolean("muted"),
                )
            },
            chat = j.getJSONArray("chat").objects().map { Message(it.getString("from"), it.getString("text"), it.getBoolean("mine")) },
        )

        private fun JSONObject.text(key: String) = if (isNull(key)) null else getString(key)
        private fun JSONArray?.texts() = if (this == null) emptyList() else List(length()) { getString(it) }
        private fun JSONArray.objects() = List(length()) { getJSONObject(it) }
    }
}
