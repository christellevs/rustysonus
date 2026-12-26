package dev.marielise.rustysonus

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.*
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.flow.drop
import kotlin.math.log10
import kotlin.math.roundToInt

val Ink = Color(0xFF2B2540)
val Soft = Color(0xFF625B78)
val Line = Color(0xFFD6CFE6)
val Tint = Color(0xFFF6F3FD)
val Press = Color(0xFFECE5FA)
val Lilac = Color(0xFFCDB6F0)
val Peach = Color(0xFFFDEEE6)
val Hot = Color(0xFFBD3F22)

sealed interface Act {
    class Tell(val what: String, vararg val with: Pair<String, Any>) : Act
    class Enter(val what: String, vararg val with: Pair<String, Any>) : Act
    class Share(val invite: String) : Act
    data object Leave : Act
    data object AllowMicrophone : Act
    data object TestSound : Act
}

@Composable
fun Screens(view: View, busy: Boolean, act: (Act) -> Unit) {
    val colors = lightColorScheme(primary = Ink, onPrimary = Color.White, background = Color.White, surface = Color.White, onSurface = Ink, onBackground = Ink, onSurfaceVariant = Soft, outline = Line, error = Hot)
    MaterialTheme(colorScheme = colors) {
        Surface(Modifier.fillMaxSize(), color = Color.White, contentColor = Ink) {
            val room = view.room
            if (room == null) Join(view, busy, act) else InRoom(room, view.offered, act)
        }
    }
}

@Composable
private fun Join(view: View, busy: Boolean, act: (Act) -> Unit) {
    val name = rememberTextFieldState()
    val pasted = rememberTextFieldState()
    var loaded by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(view.name) {
        if (!loaded && view.name.isNotEmpty()) name.setTextAndPlaceCursorAtEnd(view.name)
    }
    Box(Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState()), contentAlignment = Alignment.TopCenter) {
        Column(Modifier.widthIn(max = 480.dp).fillMaxWidth().padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("Play together", fontSize = 32.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 24.dp).semantics { heading() })
            Text("Plug in wired headphones first, to avoid echo and delay.", color = Soft)
            Field("Your name", name, "What friends will see") {
                loaded = true
                act(Act.Tell("name", "text" to it))
            }
            SoundCheck(view.check, busy, act)
            Spacer(Modifier.height(4.dp))
            if (view.offered != null) {
                Card(Tint) {
                    Text("You are invited to", color = Soft)
                    Text(view.offered, fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
                    Text("They will hear your microphone as soon as you join.", color = Soft)
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Main("Join", !busy, Modifier.weight(1f)) { act(Act.Enter("join")) }
                        Plain("Not now", Modifier.weight(1f)) {
                            pasted.clearText()
                            act(Act.Tell("dismiss"))
                        }
                    }
                }
            } else {
                Main(if (busy) "Starting…" else "Start a room", !busy, Modifier.fillMaxWidth()) { act(Act.Enter("start")) }
                Text("You get an invite to send to friends.", color = Soft)
                Spacer(Modifier.height(4.dp))
                Field("Got an invite?", pasted, "Paste it here") {
                    act(if (it.isBlank()) Act.Tell("dismiss") else Act.Tell("look", "text" to it))
                }
                if (view.recent.isNotEmpty()) {
                    Text("Go back to", Modifier.padding(top = 8.dp))
                    view.recent.forEachIndexed { i, title -> Plain(title, Modifier.fillMaxWidth(), !busy) { act(Act.Enter("back", "index" to i)) } }
                }
            }
            if (view.error != null) Text(view.error, color = Hot)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun InRoom(room: Room, offered: String?, act: (Act) -> Unit) {
    var chat by rememberSaveable { mutableStateOf(false) }
    var seen by rememberSaveable { mutableIntStateOf(0) }
    var leaving by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(chat, room.chat.size) { if (chat) seen = room.chat.size }
    BackHandler { leaving = true }

    Column(Modifier.fillMaxSize().safeDrawingPadding()) {
        Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 12.dp, top = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(room.title, Modifier.weight(1f).semantics { heading() }, fontSize = 22.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Plain("Leave") { leaving = true }
        }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(horizontal = 20.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (offered != null) item("offer") {
                Card(Tint) {
                    Text("You are invited to $offered.")
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Plain("Switch room", Modifier.weight(1f)) { act(Act.Enter("join")) }
                        Plain("Not now", Modifier.weight(1f)) { act(Act.Tell("dismiss")) }
                    }
                }
            }
            if (room.friends.isEmpty()) item("alone") {
                Card(Tint) {
                    Text("Send your friends an invite", fontSize = 19.sp, fontWeight = FontWeight.SemiBold)
                    Text(if (room.connected) "Friends can join from any network." else "Connecting to the meeting server…", color = Soft)
                    Main("Send invite", room.connected, Modifier.fillMaxWidth()) { act(Act.Share(room.invite)) }
                }
            }
            if (room.listening) item("mic") {
                Card(Peach) {
                    Text("You are only listening. Friends cannot hear you.")
                    Plain("Allow the microphone") { act(Act.AllowMicrophone) }
                }
            }
            if (room.notes.isNotEmpty()) item("notes") { Card(Peach) { for (n in room.notes) Text(n) } }
            item("me") {
                Card(Tint) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("You", Modifier.weight(1f), fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                        if (room.muted) Text("Muted", color = Hot)
                    }
                    Meter(room.level, "Your microphone")
                }
            }
            items(room.friends, key = { it.id }) { FriendCard(it, act) }
            item("beat") { BeatCard(room.beat, act) }
            if (room.adjusted.isNotEmpty()) item("adjusted") { Text("Adjusted for you: ${room.adjusted.joinToString(", ")}.", color = Soft, fontSize = 14.sp) }
            if (!room.automatic) item("automatic") { Plain("Balance volumes for me") { act(Act.Tell("automatic")) } }
        }
        Row(Modifier.fillMaxWidth().background(Tint).padding(horizontal = 16.dp, vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            val unread = room.chat.size - seen
            Toggle(if (room.muted) "Unmute" else "Mute", room.muted, Modifier.weight(1f)) { act(Act.Tell("mute", "on" to !room.muted)) }
            Plain("Invite", Modifier.weight(1f)) { act(Act.Share(room.invite)) }
            Plain(if (unread > 0) "Chat ($unread)" else "Chat", Modifier.weight(1f)) { chat = true }
        }
    }
    if (chat) ModalBottomSheet({ chat = false }, containerColor = Color.White, contentColor = Ink) { Chat(room.chat, act) }
    if (leaving) AlertDialog(
        onDismissRequest = { leaving = false },
        title = { Text("Leave the room?") },
        text = { Text("You can come back with the same invite.") },
        confirmButton = { Plain("Leave") { act(Act.Leave) } },
        dismissButton = { Plain("Stay") { leaving = false } },
        containerColor = Color.White,
    )
}

@Composable
private fun BeatCard(b: Beat, act: (Act) -> Unit) {
    Card(Tint) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Metronome", fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                Text(if (b.ready) "Anyone can change it" else "Needs someone with a microphone", color = Soft, fontSize = 14.sp)
            }
            Toggle(if (b.on) "Stop" else "Start", b.on, Modifier.semantics { contentDescription = if (b.on) "Stop metronome" else "Start metronome" }, b.ready) { act(Act.Tell("beat", "on" to !b.on)) }
        }
        Stepper("${b.bpm} bpm", "tempo") { act(Act.Tell("beat", "bpm" to b.bpm + it)) }
        var dragged by remember { mutableStateOf<Float?>(null) }
        Slider(
            dragged ?: b.bpm.toFloat(),
            {
                dragged = it
                act(Act.Tell("beat", "bpm" to it.roundToInt()))
            },
            Modifier.semantics { contentDescription = "Tempo" },
            onValueChangeFinished = { dragged = null },
            valueRange = 30f..300f,
            colors = SliderDefaults.colors(thumbColor = Ink, activeTrackColor = Lilac, inactiveTrackColor = Press),
        )
        Stepper(if (b.beats == 1) "1 beat" else "${b.beats} beats", "beats in a bar") { if (b.beats + it > 0) act(Act.Tell("beat", "beats" to b.beats + it)) }
    }
}

@Composable
private fun Stepper(text: String, what: String, step: (Int) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Plain("−", Modifier.semantics { contentDescription = "Less $what" }) { step(-1) }
        Text(text, Modifier.weight(1f), fontSize = 18.sp, textAlign = TextAlign.Center)
        Plain("+", Modifier.semantics { contentDescription = "More $what" }) { step(1) }
    }
}

@Composable
private fun FriendCard(f: Friend, act: (Act) -> Unit) {
    Column(Modifier.fillMaxWidth().border(1.dp, Line, RoundedCornerShape(16.dp)).padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(f.name, Modifier.weight(1f), fontSize = 18.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (f.connected) Text("${f.delay} ms", fontSize = 20.sp, fontWeight = FontWeight.SemiBold, color = if (f.delay > 60) Hot else Ink)
        }
        if (!f.connected) return@Column
        Text(f.health, color = if (f.trouble) Hot else Soft, fontSize = 14.sp)
        Meter(f.level, "${f.name}, sound level")
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            var dragged by remember { mutableStateOf<Float?>(null) }
            Slider(
                dragged ?: f.volume,
                {
                    dragged = it
                    act(Act.Tell("friend", "id" to f.id, "volume" to it.toDouble()))
                },
                Modifier.weight(1f).semantics { contentDescription = "Volume of ${f.name}" },
                onValueChangeFinished = { dragged = null },
                valueRange = 0f..2f,
                colors = SliderDefaults.colors(thumbColor = Ink, activeTrackColor = Lilac, inactiveTrackColor = Press),
            )
            Toggle(if (f.muted) "Muted" else "Mute", f.muted, Modifier.semantics { contentDescription = if (f.muted) "Unmute ${f.name}" else "Mute ${f.name}" }) { act(Act.Tell("friend", "id" to f.id, "muted" to !f.muted)) }
        }
    }
}

@Composable
private fun Chat(all: List<Message>, act: (Act) -> Unit) {
    val draft = rememberTextFieldState()
    val list = rememberLazyListState()
    LaunchedEffect(all.size) { if (all.isNotEmpty()) list.animateScrollToItem(all.size - 1) }
    val send = {
        if (draft.text.isNotBlank()) act(Act.Tell("say", "text" to draft.text.toString()))
        draft.clearText()
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(bottom = 16.dp).imePadding(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        LazyColumn(Modifier.heightIn(min = 120.dp, max = 360.dp).fillMaxWidth(), list, verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (all.isEmpty()) item { Text("No messages yet.", color = Soft) }
            items(all) {
                Column {
                    Text(if (it.mine) "You" else it.from, color = Soft, fontSize = 14.sp)
                    Text(it.text)
                }
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            OutlinedTextField(
                draft, Modifier.weight(1f), placeholder = { Text("Message everyone") }, lineLimits = TextFieldLineLimits.SingleLine, shape = RoundedCornerShape(12.dp),
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences, imeAction = ImeAction.Send), onKeyboardAction = { send() },
            )
            Plain("Send") { send() }
        }
    }
}

@Composable
private fun Field(label: String, state: TextFieldState, hint: String, change: (String) -> Unit) {
    LaunchedEffect(state) { snapshotFlow { state.text.toString() }.drop(1).collect { change(it) } }
    OutlinedTextField(state, Modifier.fillMaxWidth(), label = { Text(label) }, placeholder = { Text(hint) }, lineLimits = TextFieldLineLimits.SingleLine, shape = RoundedCornerShape(12.dp))
}

@Composable
private fun Card(color: Color, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(color).padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp), content = content)
}

@Composable
private fun SoundCheck(c: Check?, busy: Boolean, act: (Act) -> Unit) {
    if (c == null) return Plain("Test my microphone and headphones", Modifier.fillMaxWidth(), !busy) { act(Act.TestSound) }
    Card(if (c.silent) Peach else Tint) {
        Text(c.say, fontSize = 18.sp)
        if (!c.done) Meter(c.level, "Sound level")
        if (c.done && c.speakers) Text("Plug in headphones before you play with others, or they will hear themselves.", color = Soft, fontSize = 14.sp)
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            if (c.done) Plain("Test again", Modifier.weight(1f)) { act(Act.TestSound) }
            Plain(if (c.done) "Close" else "Stop", Modifier.weight(1f)) { act(Act.Tell("check_over")) }
        }
        if (c.silent) Plain("Allow the microphone", Modifier.fillMaxWidth()) { act(Act.AllowMicrophone) }
    }
}

/** The one thing to press on a screen. */
@Composable
private fun Main(text: String, enabled: Boolean, modifier: Modifier = Modifier, press: () -> Unit) {
    Button(press, modifier.heightIn(min = 54.dp), enabled, RoundedCornerShape(14.dp)) { Text(text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold) }
}

@Composable
private fun Plain(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, press: () -> Unit) = Toggle(text, false, modifier, enabled, press)

@Composable
private fun Toggle(text: String, on: Boolean, modifier: Modifier = Modifier, enabled: Boolean = true, press: () -> Unit) {
    OutlinedButton(
        press, modifier.heightIn(min = 48.dp), enabled, RoundedCornerShape(12.dp),
        ButtonDefaults.outlinedButtonColors(containerColor = if (on) Peach else Color.White, contentColor = if (on) Hot else Ink),
        border = BorderStroke(if (on) 1.5.dp else 1.dp, if (on) Hot else Line), contentPadding = PaddingValues(horizontal = 14.dp),
    ) { Text(text, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis) }
}

@Composable
private fun Meter(level: Float, what: String) {
    val part = ((20 * log10(level.coerceAtLeast(1e-5f)) + 60) / 60).coerceIn(0f, 1f)
    Box(Modifier.fillMaxWidth().height(10.dp).clip(RoundedCornerShape(5.dp)).background(Press).semantics { contentDescription = what }) {
        Box(Modifier.fillMaxHeight().fillMaxWidth(part).background(if (level > 0.9f) Hot else Lilac))
    }
}
