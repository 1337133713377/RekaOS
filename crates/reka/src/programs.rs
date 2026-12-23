//! What the Start menu contains, with the icons.
//!
//! Only the shell knows that, and asking it loads the extensions of other programs into
//! the process that asks. Some of them are slow, leak or crash, which must not happen to
//! a window manager. So another process does it, for as long as there is something to ask:
//! `reka.exe --programs`, which reads questions on its input and answers on its output.

use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use reka_core::image::Image;
use reka_core::launcher::is_uninstaller;
use reka_core::Size;
use serde::{Deserialize, Serialize};
use windows::core::{Error, Interface, Result, GUID, HSTRING, PWSTR};
use windows::Win32::Foundation::{E_FAIL, SIZE};
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, FOLDERID_CommonPrograms, FOLDERID_CommonStartup,
    FOLDERID_Programs, FOLDERID_Startup, IEnumShellItems, IShellItem, IShellItemImageFactory,
    SHCreateItemFromParsingName, SHGetFileInfoW, SHGetKnownFolderItem, SHGetKnownFolderPath,
    KF_FLAG_DONT_VERIFY, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SIGDN, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;

use crate::ui::decode;

/// Argument that makes `reka.exe` answer these questions.
pub const ARGUMENT: &str = "--programs";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    /// What the shell opens.
    pub id: String,
}

#[derive(Serialize, Deserialize)]
struct List {
    programs: Vec<Program>,
    /// What went wrong, if anything did.
    errors: Vec<String>,
}

/// Comes before the pixels, on its own line.
#[derive(Serialize, Deserialize)]
struct Picture {
    w: i32,
    h: i32,
}

/// What a program is called, from what it says about itself, or from its file.
pub fn name_of(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let known = description(path).filter(|name| !name.trim().is_empty());
    known.unwrap_or_else(|| file.trim_end_matches(".exe").to_owned())
}

fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the buffer has the size that the system asks for. What is found inside points
    // to it, in a number of characters given with it, and is copied before it goes away.
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let find = |what: &str| {
            let (mut found, mut length) = (std::ptr::null_mut(), 0);
            let is_there =
                VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(what), &mut found, &mut length);
            (is_there.as_bool() && !found.is_null() && length > 0).then_some((found, length))
        };
        // A language and an encoding.
        const PAIR: u32 = 4;
        let (languages, _) =
            find(r"\VarFileInfo\Translation").filter(|(_, length)| *length >= PAIR)?;
        let [language, encoding] = languages.cast::<[u16; 2]>().read_unaligned();
        let name = format!(r"\StringFileInfo\{language:04x}{encoding:04x}\FileDescription");
        let (text, length) = find(&name)?;
        let units: Vec<u16> =
            (0..length as usize).map(|n| text.cast::<u16>().add(n).read_unaligned()).collect();
        let end = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..end]))
    }
}

// ----- The side that asks -----

/// The other process. It stops as soon as this is dropped, whatever it is doing.
pub struct Helper {
    process: Child,
    questions: ChildStdin,
    answers: BufReader<ChildStdout>,
}

impl Helper {
    pub fn start() -> io::Result<Self> {
        let mut process = Command::new(std::env::current_exe()?)
            .arg(ARGUMENT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0)
            .spawn()?;
        let pipes = process.stdin.take().zip(process.stdout.take());
        let (questions, answers) = pipes.ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(Self { process, questions, answers: BufReader::new(answers) })
    }

    fn ask<T: for<'de> Deserialize<'de>>(&mut self, question: &str) -> io::Result<T> {
        writeln!(self.questions, "{question}")?;
        self.questions.flush()?;
        let mut answer = String::new();
        self.answers.read_line(&mut answer)?;
        Ok(serde_json::from_str(&answer)?)
    }

    pub fn list(&mut self) -> io::Result<Vec<Program>> {
        let list: List = self.ask("list")?;
        for error in list.errors {
            log::warn!("programs: {error}");
        }
        Ok(list.programs)
    }

    /// The icon of something that the shell can open. `None` if it has none.
    pub fn icon(&mut self, id: &str, side: u32) -> io::Result<Option<Image>> {
        /// Larger ones would be a mistake.
        const LARGEST: i32 = 1024;
        if id.contains(['\r', '\n']) {
            return Ok(None);
        }
        let Picture { w, h } = self.ask(&format!("icon {side} {id}"))?;
        if !(0..=LARGEST).contains(&w) || !(0..=LARGEST).contains(&h) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut pixels = vec![0; (w * h * 4) as usize];
        self.answers.read_exact(&mut pixels)?;
        Ok(Image::new(Size { w, h }, pixels))
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

// ----- The side that answers -----

/// Body of the other process: answers until nobody asks anymore.
pub fn serve() -> io::Result<()> {
    // SAFETY: first COM call of this thread. The shell only works in an apartment.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut out = io::stdout().lock();
    for question in io::stdin().lock().lines() {
        let question = question?;
        if let Some(rest) = question.strip_prefix("icon ") {
            let (side, id) = rest.split_once(' ').unwrap_or_default();
            let icon = side.parse().ok().and_then(|side| icon(id, side).ok());
            let size = icon.as_ref().map_or(Size { w: 0, h: 0 }, Image::size);
            serde_json::to_writer(&mut out, &Picture { w: size.w, h: size.h })?;
            out.write_all(b"\n")?;
            out.write_all(icon.as_ref().map_or(&[], Image::pixels))?;
        } else {
            serde_json::to_writer(&mut out, &list())?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
    }
    Ok(())
}

fn list() -> List {
    let mut list = List { programs: Vec::new(), errors: Vec::new() };
    let mut names = HashSet::new();
    let mut add = |program: Program| {
        let is_new = !program.name.is_empty() && names.insert(program.name.to_lowercase());
        if is_new && !is_uninstaller(&program.name, &program.id) {
            list.programs.push(program);
        }
    };
    // Everything is there, including what comes from the Store.
    if let Err(e) = applications(&mut add) {
        list.errors.push(format!("no list of applications: {e}"));
    }
    // Except what was just installed, and the administration tools.
    let known = |folders: [&GUID; 2]| folders.map(known_folder).into_iter().flatten();
    let startup: Vec<String> = known([&FOLDERID_Startup, &FOLDERID_CommonStartup]).collect();
    for folder in known([&FOLDERID_Programs, &FOLDERID_CommonPrograms]) {
        shortcuts(Path::new(&folder), &startup, 0, &mut add);
    }
    list
}

fn applications(add: &mut impl FnMut(Program)) -> Result<()> {
    // SAFETY: `batch` and `count` are writable.
    unsafe {
        let folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DONT_VERIFY, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut batch = [const { None }; 32];
            let mut count = 0;
            items.Next(&mut batch, Some(&mut count))?;
            if count == 0 {
                return Ok(());
            }
            for item in batch.into_iter().flatten() {
                let name = display_name(&item, SIGDN_NORMALDISPLAY);
                let id = display_name(&item, SIGDN_PARENTRELATIVEPARSING);
                if let (Ok(name), Ok(id)) = (name, id) {
                    add(Program { name, id: format!(r"shell:AppsFolder\{id}") });
                }
            }
        }
    }
}

/// The shortcuts of a folder and of the ones inside, except those of the startup.
fn shortcuts(folder: &Path, except: &[String], depth: u32, add: &mut impl FnMut(Program)) {
    const DEEPEST: u32 = 5;
    let is_startup = except.iter().any(|e| Path::new(e) == folder);
    let Some(files) = std::fs::read_dir(folder).ok().filter(|_| !is_startup) else { return };
    for file in files.flatten() {
        let path = file.path();
        if file.file_type().is_ok_and(|kind| kind.is_dir()) {
            if depth < DEEPEST {
                shortcuts(&path, except, depth + 1, add);
            }
            continue;
        }
        let kind = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
        if !["lnk", "url", "appref-ms"].iter().any(|k| kind.eq_ignore_ascii_case(k)) {
            continue;
        }
        if let (Some(id), Some(stem)) = (path.to_str(), path.file_stem().and_then(|s| s.to_str())) {
            // Those of Windows are translated.
            let name = item(id).and_then(|item| display_name(&item, SIGDN_NORMALDISPLAY));
            let name = name.unwrap_or_default();
            let name = name.strip_suffix(&format!(".{kind}")).unwrap_or(&name);
            let name = if name.is_empty() { stem } else { name };
            add(Program { name: name.to_owned(), id: id.to_owned() });
        }
    }
}

fn known_folder(id: &GUID) -> Option<String> {
    // SAFETY: the text is ours to release.
    unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok().and_then(|path| take(path)) }
}

fn item(id: &str) -> Result<IShellItem> {
    // SAFETY: the text is null-terminated.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(id), None) }
}

fn display_name(item: &IShellItem, kind: SIGDN) -> Result<String> {
    // SAFETY: the text is ours to release.
    unsafe { take(item.GetDisplayName(kind)?).ok_or_else(|| E_FAIL.into()) }
}

/// # Safety
/// The text must be valid, and is released.
unsafe fn take(text: PWSTR) -> Option<String> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let copy = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        copy
    }
}

fn icon(id: &str, side: i32) -> Result<Image> {
    let pictures: Result<IShellItemImageFactory> = item(id)?.cast();
    if let Ok(pictures) = pictures {
        // SAFETY: the bitmap is ours to release, after it was copied.
        unsafe {
            let bitmap = pictures.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY)?;
            let image = decode::from_bitmap(bitmap);
            let _ = DeleteObject(bitmap.into());
            if image.is_ok() {
                return image;
            }
        }
    }
    // The old way.
    let mut info = SHFILEINFOW::default();
    let size = size_of::<SHFILEINFOW>() as u32;
    // SAFETY: `info` is writable and has this size. The icon is ours to release, after it
    // was copied.
    unsafe {
        let none = FILE_FLAGS_AND_ATTRIBUTES(0);
        let flags = SHGFI_ICON | SHGFI_LARGEICON;
        SHGetFileInfoW(&HSTRING::from(id), none, Some(&mut info), size, flags);
        if info.hIcon.is_invalid() {
            return Err(Error::from_hresult(E_FAIL));
        }
        let image = decode::from_icon(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        image
    }
}
