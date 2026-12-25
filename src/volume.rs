use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{Interface, PWSTR, Result};

const SHORTEST_NAME: usize = 3;

struct Voice {
    volume: ISimpleAudioVolume,
    program: String,
    id: String,
    sounding: bool,
}

#[derive(Default)]
pub struct Player(Vec<ISimpleAudioVolume>);

impl Player {
    pub fn find(app: &str) -> Self {
        let voices = voices().unwrap_or_default();
        let names: Vec<_> = voices
            .iter()
            .map(|voice| (voice.program.as_str(), voice.id.as_str(), voice.sounding))
            .collect();
        let chosen = choose(app, &names);
        let volumes = voices.into_iter().zip(chosen).filter(|(_, chosen)| *chosen);
        Self(volumes.map(|(voice, _)| voice.volume).collect())
    }

    pub fn level(&self) -> Option<f32> {
        let levels = self.0.iter().filter_map(|volume| unsafe {
            let muted = volume.GetMute().ok()?.as_bool();
            if muted { Some(0.0) } else { volume.GetMasterVolume().ok() }
        });
        levels.reduce(f32::max)
    }

    pub fn set(&self, level: f32) {
        for volume in &self.0 {
            unsafe {
                let _ = volume.SetMute(false, std::ptr::null());
                let _ = volume.SetMasterVolume(level, std::ptr::null());
            }
        }
    }
}

fn choose(app: &str, voices: &[(&str, &str, bool)]) -> Vec<bool> {
    let own: Vec<bool> = voices.iter().map(|(program, id, _)| belongs(app, program, id)).collect();
    if own.contains(&true) {
        return own;
    }
    let mut sounding = voices.iter().filter(|(.., sounding)| *sounding).map(|voice| voice.0);
    match sounding.next() {
        Some(only) if !app.is_empty() && sounding.all(|other| other == only) => {
            voices.iter().map(|(program, ..)| *program == only).collect()
        }
        _ => own,
    }
}

fn belongs(app: &str, program: &str, id: &str) -> bool {
    let named = program.len() >= SHORTEST_NAME && app.to_lowercase().contains(program);
    named || (!id.is_empty() && id.eq_ignore_ascii_case(app))
}

fn voices() -> Result<Vec<Voice>> {
    let mut voices = Vec::new();
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            let sessions = || -> Result<IAudioSessionEnumerator> {
                let manager: IAudioSessionManager2 =
                    devices.Item(index)?.Activate(CLSCTX_ALL, None)?;
                manager.GetSessionEnumerator()
            };
            let Ok(sessions) = sessions() else { continue };
            for index in 0..sessions.GetCount().unwrap_or(0) {
                voices.extend(sessions.GetSession(index).and_then(|session| voice(&session)));
            }
        }
    }
    Ok(voices)
}

unsafe fn voice(session: &IAudioSessionControl) -> Result<Voice> {
    unsafe {
        let details: IAudioSessionControl2 = session.cast()?;
        let process =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, details.GetProcessId()?)?;
        let (program, id) = (program(process), id(process));
        let _ = CloseHandle(process);
        Ok(Voice {
            volume: session.cast()?,
            program: program?,
            id,
            sounding: session.GetState()? == AudioSessionStateActive,
        })
    }
}

unsafe fn program(process: HANDLE) -> Result<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path.as_mut_ptr()),
            &mut length,
        )?;
    }
    Ok(short_name(&String::from_utf16_lossy(&path[..length as usize])))
}

unsafe fn id(process: HANDLE) -> String {
    let mut id = [0u16; 256];
    let mut length = id.len() as u32;
    let status =
        unsafe { GetApplicationUserModelId(process, &mut length, Some(PWSTR(id.as_mut_ptr()))) };
    if status.0 != 0 || length == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&id[..length as usize - 1])
}

fn short_name(path: &str) -> String {
    let file = path.rsplit('\\').next().unwrap_or(path).to_lowercase();
    file.strip_suffix(".exe").unwrap_or(&file).to_string()
}

#[cfg(test)]
pub fn levels() -> Vec<(String, f32)> {
    let level = |voice: Voice| {
        let level = unsafe { voice.volume.GetMasterVolume().unwrap() };
        (voice.program, level)
    };
    voices().unwrap().into_iter().map(level).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_player_is_known_by_its_program_or_id() {
        assert_eq!(short_name(r"C:\Apps\Deezer.exe"), "deezer");
        for app in ["com.deezer.deezer-desktop", "Deezer.62021768415AF_q7m17pa7q8kj0!Deezer.Music"]
        {
            assert!(belongs(app, "deezer", ""));
            assert!(!belongs(app, "brave", ""));
        }
        assert!(belongs("Some.Player_1!App", "media", "some.player_1!app"));
        assert!(!belongs("", "deezer", ""));
        assert!(!belongs("vlc.exe", "c", ""));
    }

    #[test]
    fn other_programs_keep_their_volume() {
        let voices = [("deezer", "", true), ("discord", "", true), ("deezer", "", false)];
        assert_eq!(choose("Deezer", &voices), [true, false, true]);
        assert_eq!(choose("308046B0AF4A39CB", &voices), [false; 3]);
    }

    #[test]
    fn an_unknown_player_is_the_only_program_making_sound() {
        let voices = [("firefox", "", true), ("discord", "", false), ("firefox", "", true)];
        assert_eq!(choose("308046B0AF4A39CB", &voices), [true, false, true]);
        assert_eq!(choose("", &voices), [false; 3]);
    }
}
