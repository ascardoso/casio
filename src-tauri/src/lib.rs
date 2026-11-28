use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

const APP_NAME: &str = "CZ-101 Studio";

#[derive(Default)]
struct MidiState {
    output: Mutex<Option<MidiOutputConnection>>,
    input: Mutex<Option<MidiInputConnection<()>>>,
    /// While a handshake is running, incoming MIDI is also forwarded here.
    listener: Arc<Mutex<Option<mpsc::Sender<Vec<u8>>>>>,
}

#[derive(Serialize)]
struct MidiPortInfo {
    index: usize,
    name: String,
}

/// Payload of the "midi-message" event sent to the frontend.
#[derive(Clone, Serialize)]
struct MidiMessageEvent {
    timestamp: u64,
    bytes: Vec<u8>,
}

fn midi_error(context: &str, error: impl std::fmt::Display) -> String {
    format!("{context}: {error}")
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|e| midi_error("MIDI state lock failed", e))
}

/// Checks that `bytes` is exactly one well-formed MIDI message:
/// a channel/system message of the correct length, or a framed SysEx.
fn validate_midi_message(bytes: &[u8]) -> Result<(), String> {
    let status = *bytes.first().ok_or("MIDI message cannot be empty")?;

    if status < 0x80 {
        return Err("First byte must be a status byte (0x80 or higher)".into());
    }

    // System Exclusive: F0 <7-bit data...> F7
    if status == 0xF0 {
        if bytes.len() < 3 || bytes.last() != Some(&0xF7) {
            return Err("SysEx must start with F0 and end with F7".into());
        }
        if bytes[1..bytes.len() - 1].iter().any(|b| *b > 0x7F) {
            return Err("SysEx data bytes must be 7-bit (0x00-0x7F)".into());
        }
        return Ok(());
    }

    let expected_len = match status & 0xF0 {
        0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => 3,
        0xC0 | 0xD0 => 2,
        _ => match status {
            0xF1 | 0xF3 => 2,
            0xF2 => 3,
            0xF6 | 0xF8 | 0xFA | 0xFB | 0xFC | 0xFE | 0xFF => 1,
            _ => return Err(format!("Unsupported status byte {status:02X}")),
        },
    };

    if bytes.len() != expected_len {
        return Err(format!(
            "Status {status:02X} needs {expected_len} byte(s), got {}",
            bytes.len()
        ));
    }
    if bytes[1..].iter().any(|b| *b > 0x7F) {
        return Err("Data bytes must be 7-bit (0x00-0x7F)".into());
    }
    Ok(())
}

#[tauri::command]
fn midi_list_ports() -> Result<Vec<MidiPortInfo>, String> {
    let midi_out =
        MidiOutput::new(APP_NAME).map_err(|e| midi_error("Cannot initialize MIDI output", e))?;

    Ok(midi_out
        .ports()
        .iter()
        .enumerate()
        .map(|(index, port)| MidiPortInfo {
            index,
            name: midi_out
                .port_name(port)
                .unwrap_or_else(|_| "Unknown MIDI output".to_string()),
        })
        .collect())
}

#[tauri::command]
fn midi_list_inputs() -> Result<Vec<MidiPortInfo>, String> {
    let midi_in =
        MidiInput::new(APP_NAME).map_err(|e| midi_error("Cannot initialize MIDI input", e))?;

    Ok(midi_in
        .ports()
        .iter()
        .enumerate()
        .map(|(index, port)| MidiPortInfo {
            index,
            name: midi_in
                .port_name(port)
                .unwrap_or_else(|_| "Unknown MIDI input".to_string()),
        })
        .collect())
}

#[tauri::command]
fn midi_connect_output(index: usize, state: State<'_, MidiState>) -> Result<String, String> {
    let midi_out =
        MidiOutput::new(APP_NAME).map_err(|e| midi_error("Cannot initialize MIDI output", e))?;

    let ports = midi_out.ports();
    let port = ports
        .get(index)
        .ok_or_else(|| format!("MIDI output port {index} does not exist"))?;

    let name = midi_out
        .port_name(port)
        .map_err(|e| midi_error("Cannot read MIDI port name", e))?;

    let connection = midi_out
        .connect(port, "cz101-studio-output")
        .map_err(|e| midi_error("Cannot connect to MIDI output", e))?;

    // Replacing the old connection drops (closes) it.
    *lock(&state.output)? = Some(connection);

    Ok(format!("Connected MIDI output: {name}"))
}

/// Connects a MIDI input and forwards every incoming message to the
/// frontend as a "midi-message" event. SysEx is NOT filtered out
/// (midir ignores it by default unless told otherwise).
#[tauri::command]
fn midi_connect_input(
    index: usize,
    app: AppHandle,
    state: State<'_, MidiState>,
) -> Result<String, String> {
    let mut midi_in =
        MidiInput::new(APP_NAME).map_err(|e| midi_error("Cannot initialize MIDI input", e))?;

    // Receive everything: SysEx, timing clock, active sensing.
    midi_in.ignore(Ignore::None);

    let ports = midi_in.ports();
    let port = ports
        .get(index)
        .ok_or_else(|| format!("MIDI input port {index} does not exist"))?;

    let name = midi_in
        .port_name(port)
        .map_err(|e| midi_error("Cannot read MIDI port name", e))?;

    let handle = app.clone();
    let listener = state.listener.clone();
    let connection = midi_in
        .connect(
            port,
            "cz101-studio-input",
            move |timestamp, message, _| {
                if let Ok(guard) = listener.lock() {
                    if let Some(tx) = guard.as_ref() {
                        let _ = tx.send(message.to_vec());
                    }
                }
                let _ = handle.emit(
                    "midi-message",
                    MidiMessageEvent {
                        timestamp,
                        bytes: message.to_vec(),
                    },
                );
            },
            (),
        )
        .map_err(|e| midi_error("Cannot connect to MIDI input", e))?;

    *lock(&state.input)? = Some(connection);

    Ok(format!("Connected MIDI input: {name}"))
}

/// Sends exactly one well-formed MIDI message (including framed SysEx).
/// The current UI only uses this for test notes; patch transfer stays
/// disabled until the CZ-101 SysEx format is verified.
#[tauri::command]
fn midi_send_message(bytes: Vec<u8>, state: State<'_, MidiState>) -> Result<String, String> {
    validate_midi_message(&bytes)?;

    let mut output = lock(&state.output)?;
    let connection = output
        .as_mut()
        .ok_or_else(|| "Connect a MIDI output first".to_string())?;

    connection
        .send(&bytes)
        .map_err(|e| midi_error("MIDI send failed", e))?;

    Ok(format!("Sent MIDI bytes: {bytes:02X?}"))
}

/// Read-only request for one tone dump from a CZ-101/CZ-1000.
///
/// Sends `F0 44 00 00 7n 10 <program> 7n 31 F7`, the same request form
/// that was verified to make the unit reply. Only the known-safe request
/// function (0x10) can be sent from here; no tone data is ever written.
///
/// Program: 00-0F presets, 20-2F internal, 40-4F cartridge, 60 temp area.
#[tauri::command]
fn midi_request_tone(
    program: u8,
    channel: u8,
    state: State<'_, MidiState>,
) -> Result<String, String> {
    if channel > 15 {
        return Err("MIDI channel must be 0-15".into());
    }
    if !matches!(program, 0x00..=0x0F | 0x20..=0x2F | 0x40..=0x4F | 0x60) {
        return Err(format!("Invalid CZ program number {program:02X}"));
    }

    let request = [
        0xF0, 0x44, 0x00, 0x00, 0x70 | channel, 0x10, program, 0x70 | channel, 0x31, 0xF7,
    ];

    let mut output = lock(&state.output)?;
    let connection = output
        .as_mut()
        .ok_or_else(|| "Connect a MIDI output first".to_string())?;

    connection
        .send(&request)
        .map_err(|e| midi_error("MIDI send failed", e))?;

    Ok(format!("Requested tone {program:02X}: {request:02X?}"))
}

#[tauri::command]
fn midi_disconnect_output(state: State<'_, MidiState>) -> Result<String, String> {
    *lock(&state.output)? = None;
    Ok("MIDI output disconnected".to_string())
}

#[tauri::command]
fn midi_disconnect_input(state: State<'_, MidiState>) -> Result<String, String> {
    *lock(&state.input)? = None;
    Ok("MIDI input disconnected".to_string())
}

const TONE_LEN: usize = 128;

/// Same plausibility checks the frontend uses; refuses garbage tones.
fn check_tone_layout(t: &[u8]) -> Result<(), String> {
    let end_steps = [20usize, 37, 54, 77, 94, 111];
    let ok = t.len() == TONE_LEN
        && t[0] <= 0x0F
        && t[1] <= 1
        && t[3] <= 0x2F
        && matches!(t[4], 0x08 | 0x04 | 0x20 | 0x02)
        && end_steps.iter().all(|&i| t[i] <= 7);
    if ok {
        Ok(())
    } else {
        Err("Tone data failed the layout check; refusing to send it".into())
    }
}

/// 128 tone bytes -> 256 nibble bytes, low nibble first.
fn encode_tone_payload(tone: &[u8]) -> Vec<u8> {
    tone.iter().flat_map(|b| [b & 0x0F, b >> 4]).collect()
}

fn wait_for(
    rx: &mpsc::Receiver<Vec<u8>>,
    timeout: Duration,
    done: impl Fn(&[u8]) -> bool,
) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!("Timed out waiting for the synth (received {} byte(s): {:02X?})", buf.len(), buf));
        }
        match rx.recv_timeout(left) {
            Ok(msg) => {
                buf.extend_from_slice(&msg);
                if done(&buf) {
                    return Ok(buf);
                }
            }
            Err(_) => return Err(format!("Timed out waiting for the synth (received {} byte(s): {:02X?})", buf.len(), buf)),
        }
    }
}

/// Spec dialogue: F0 44 00 00 7n 20 <program> -> wait for F0 44 00 00 7n 30 -> data + F7.
fn send_with_handshake(
    conn: &mut MidiOutputConnection,
    rx: &mpsc::Receiver<Vec<u8>>,
    header: &[u8],
    payload: &[u8],
    ch: u8,
) -> Result<String, String> {
    conn.send(header)
        .map_err(|e| midi_error("MIDI send failed", e))?;

    let ready = [0xF0, 0x44, 0x00, 0x00, ch, 0x30];
    if let Err(e) = wait_for(rx, Duration::from_millis(2000), |b| {
        b.windows(ready.len()).any(|w| w == ready)
    }) {
        // Close the SysEx we opened so nothing is left half-sent.
        let _ = conn.send(&[0xF7]);
        return Err(format!(
            "{e}: no ready reply to the send request, transfer aborted. \
             If the synth now seems unresponsive, power-cycle it."
        ));
    }

    let mut data = payload.to_vec();
    data.push(0xF7);
    conn.send(&data)
        .map_err(|e| midi_error("MIDI send failed", e))?;

    match wait_for(rx, Duration::from_millis(1500), |b| b.contains(&0xF7)) {
        Ok(_) => Ok("Tone sent; the synth acknowledged.".into()),
        Err(_) => Ok("Tone sent; no acknowledgement was seen (check by ear).".into()),
    }
}

/// Sends one tone (128 bytes) to the temp area (program 60), an internal slot
/// (20-2F) or a cartridge slot (40-4F). Presets (ROM) are refused. Layout is
/// validated first.
#[tauri::command]
async fn midi_send_tone(
    tone: Vec<u8>,
    channel: u8,
    program: u8,
    single_message: bool,
    state: State<'_, MidiState>,
) -> Result<String, String> {
    if channel > 15 {
        return Err("MIDI channel must be 0-15".into());
    }
    check_tone_layout(&tone)?;
    if !matches!(program, 0x20..=0x2F | 0x40..=0x4F | 0x60) {
        return Err(format!(
            "Program {program:02X} is not a writable target (use 60 = temp, 20-2F = internal or 40-4F = cartridge)"
        ));
    }

    let ch = 0x70 | channel;
    let header = [0xF0, 0x44, 0x00, 0x00, ch, 0x20, program];
    let payload = encode_tone_payload(&tone);

    let mut out = lock(&state.output)?;
    let conn = out
        .as_mut()
        .ok_or_else(|| "Connect a MIDI output first".to_string())?;

    if single_message {
        let mut msg = header.to_vec();
        msg.extend_from_slice(&payload);
        msg.push(0xF7);
        conn.send(&msg)
            .map_err(|e| midi_error("MIDI send failed", e))?;
        return Ok(format!(
            "Sent {} bytes as one message to program {:02X} (no handshake).",
            msg.len(),
            program
        ));
    }

    if lock(&state.input)?.is_none() {
        return Err("Connect the MIDI input first: the handshake needs the synth's replies".into());
    }
    let (tx, rx) = mpsc::channel();
    *lock(&state.listener)? = Some(tx);
    let outcome = send_with_handshake(conn, &rx, &header, &payload, ch);
    if let Ok(mut l) = state.listener.lock() {
        *l = None;
    }
    outcome
}

#[cfg(test)]
mod tone_tests {
    use super::*;

    #[test]
    fn payload_is_low_nibble_first() {
        assert_eq!(encode_tone_payload(&[0x5F, 0xA3]), vec![0x0F, 0x05, 0x03, 0x0A]);
    }

    #[test]
    fn layout_check_rejects_garbage() {
        assert!(check_tone_layout(&[0xAB; 128]).is_err());
        assert!(check_tone_layout(&[0u8; 10]).is_err());
    }
}

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Serialize)]
struct LibraryFile {
    path: String,
    json: Option<String>,
}

fn library_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| midi_error("Cannot find app data directory", e))?;
    std::fs::create_dir_all(&dir).map_err(|e| midi_error("Cannot create app data directory", e))?;
    Ok(dir.join("library.json"))
}

/// Loads the auto-saved library (None if it does not exist yet).
#[tauri::command]
fn library_load(app: AppHandle) -> Result<LibraryFile, String> {
    let path = library_path(&app)?;
    // One-time carry-over from the folder of the app's pre-rename identifier.
    if !path.exists() {
        if let Some(root) = path.parent().and_then(|dir| dir.parent()) {
            let old = root.join("com.local.casio-cz1-studio").join("library.json");
            if old.exists() {
                let _ = std::fs::copy(&old, &path);
            }
        }
    }
    let json = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(midi_error("Cannot read library file", e)),
    };
    Ok(LibraryFile {
        path: path.display().to_string(),
        json,
    })
}

/// Saves the library atomically (temp file + rename) and keeps one
/// previous copy as library.json.bak.
#[tauri::command]
fn library_save(app: AppHandle, json: String) -> Result<String, String> {
    if json.len() as u64 > MAX_FILE_BYTES {
        return Err("Library is too large to save".into());
    }
    serde_json::from_str::<serde_json::Value>(&json)
        .map_err(|e| midi_error("Refusing to save invalid JSON", e))?;

    let path = library_path(&app)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &json).map_err(|e| midi_error("Cannot write library file", e))?;
    if path.exists() {
        let _ = std::fs::copy(&path, path.with_extension("json.bak"));
    }
    std::fs::rename(&tmp, &path).map_err(|e| midi_error("Cannot replace library file", e))?;
    Ok(path.display().to_string())
}

fn checked_json_path(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    let is_json = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    if is_json {
        Ok(p)
    } else {
        Err("Only .json files are supported".into())
    }
}

/// Writes a user-chosen export file (path comes from the save dialog).
#[tauri::command]
fn write_text_file(path: String, contents: String) -> Result<(), String> {
    let p = checked_json_path(&path)?;
    if contents.len() as u64 > MAX_FILE_BYTES {
        return Err("File is too large".into());
    }
    std::fs::write(p, contents).map_err(|e| midi_error("Cannot write file", e))
}

/// Reads a user-chosen .syx file as raw bytes (path comes from the open dialog).
#[tauri::command]
fn read_binary_file(path: String) -> Result<Vec<u8>, String> {
    let p = PathBuf::from(&path);
    let is_syx = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("syx"))
        .unwrap_or(false);
    if !is_syx {
        return Err("Only .syx files are supported".into());
    }
    let meta = std::fs::metadata(&p).map_err(|e| midi_error("Cannot read file", e))?;
    if meta.len() > 1024 * 1024 {
        return Err("File is too large for a SysEx import".into());
    }
    std::fs::read(p).map_err(|e| midi_error("Cannot read file", e))
}

/// Reads a user-chosen import file (path comes from the open dialog).
#[tauri::command]
fn read_text_file(path: String) -> Result<String, String> {
    let p = checked_json_path(&path)?;
    let meta = std::fs::metadata(&p).map_err(|e| midi_error("Cannot read file", e))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err("File is too large".into());
    }
    std::fs::read_to_string(p).map_err(|e| midi_error("Cannot read file", e))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(MidiState::default())
        .invoke_handler(tauri::generate_handler![
            midi_list_ports,
            midi_list_inputs,
            midi_connect_output,
            midi_connect_input,
            midi_send_message,
            midi_send_tone,
            midi_request_tone,
            midi_disconnect_output,
            midi_disconnect_input,
            library_load,
            library_save,
            write_text_file,
            read_text_file,
            read_binary_file
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
