//! The lower of the two layers that a window has. GPUI has the upper one, which can be
//! seen through. See `vendor/README.md`.

use super::{
    FORMAT, Next,
    proof::{Proof, Table},
};
use anyhow::{Context as _, Result, bail};
use gpui::{App, Empty, IntoElement, Window};
use pica_edit::Gpu;
use pica_library::media::colors_of;
use std::{
    ffi::OsString,
    mem::zeroed,
    os::windows::ffi::OsStringExt as _,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::mpsc::{Receiver, TryRecvError, channel},
    thread,
    time::{Duration, Instant},
};
use wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
        DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
        QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    },
    Foundation::HWND,
    Graphics::Gdi::{
        CreateDCW, DeleteDC, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW,
        MonitorFromWindow,
    },
    UI::ColorSystem::GetICMProfileW,
};

/// How long photos wait for what a screen has to be told. After that, it gets sRGB.
const PATIENCE: Duration = Duration::from_secs(1);

/// Which screen the window is on.
struct Screen {
    window: HWND,
    monitor: HMONITOR,
    /// What to tell it, if somebody is finding that out.
    table: Option<(Receiver<Option<Table>>, Instant)>,
}

impl Screen {
    fn new(window: HWND) -> Self {
        Self {
            window,
            monitor: null_mut(),
            table: None,
        }
    }

    /// Has to be asked before every picture. If it's another one than before, it takes a
    /// moment until there's something to tell it.
    fn news(&mut self) -> News {
        // SAFETY: a window that isn't there any more is on the nearest one, too.
        let monitor = unsafe { MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST) };
        if monitor != self.monitor {
            self.monitor = monitor;
            let (done, table) = channel();
            let monitor = monitor as usize;
            // That's in a file, and there are many colors to work out.
            thread::spawn(move || {
                let _ = done.send(profile_of(monitor as HMONITOR).and_then(|p| colors_of(&p)));
            });
            self.table = Some((table, Instant::now()));
        }
        let Some((table, since)) = &self.table else {
            return News::Same;
        };
        let found = match table.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) if since.elapsed() < PATIENCE => return News::Later,
            Err(_) => None,
        };
        self.table = None;
        News::Other(found)
    }
}

enum News {
    Same,
    Later,
    /// It has to be told these from now on, or takes sRGB.
    Other(Option<Table>),
}

/// The file that says what a screen's colors are. None if Windows itself takes care of that,
/// for HDR or for any screen since Windows 11: then a window is sRGB.
fn profile_of(monitor: HMONITOR) -> Option<Vec<u8>> {
    // SAFETY: everything is as large as it says, and the texts end with a zero.
    unsafe {
        let mut about: MONITORINFOEXW = zeroed();
        about.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, (&raw mut about).cast()) == 0 || is_managed(&about.szDevice) {
            return None;
        }
        let screen = CreateDCW(null(), about.szDevice.as_ptr(), null(), null());
        if screen.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        let has = GetICMProfileW(screen, &mut length, path.as_mut_ptr()) != 0;
        DeleteDC(screen);
        let end = path.iter().position(|letter| *letter == 0)?;
        let path = PathBuf::from(OsString::from_wide(&path[..end]));
        // Without a folder, it's in the one for all of them.
        let path = match path.is_absolute() {
            true => path,
            false => PathBuf::from(std::env::var_os("SystemRoot")?)
                .join(r"System32\spool\drivers\color")
                .join(path),
        };
        has.then(|| std::fs::read(path).ok()).flatten()
    }
}

/// Whether Windows turns colors into those of a screen by itself.
///
/// SAFETY: the name has to end with a zero.
unsafe fn is_managed(name: &[u16]) -> bool {
    /// In what Windows says about it: that it's on, and that it is for what isn't HDR.
    const ON: u32 = 0b110;
    // SAFETY: Windows is told how large everything is, and how much there's room for.
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != 0 {
            return false;
        }
        let mut all: Vec<DISPLAYCONFIG_PATH_INFO> = vec![zeroed(); paths as usize];
        let mut others: Vec<DISPLAYCONFIG_MODE_INFO> = vec![zeroed(); modes as usize];
        let found = QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            all.as_mut_ptr(),
            &mut modes,
            others.as_mut_ptr(),
            null_mut(),
        );
        if found != 0 {
            return false;
        }
        all.iter().take(paths as usize).any(|path| {
            let mut source: DISPLAYCONFIG_SOURCE_DEVICE_NAME = zeroed();
            source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of_val(&source) as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0
                || source.viewGdiDeviceName[..] != name[..]
            {
                return false;
            }
            let mut colors: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO = zeroed();
            colors.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of_val(&colors) as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            };
            DisplayConfigGetDeviceInfo(&mut colors.header) == 0 && colors.Anonymous.value & ON != 0
        })
    }
}

pub struct Ground {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    screen: Screen,
    proof: Proof,
    /// What's drawn to, and how the shader gets it.
    picture: Option<(wgpu::Texture, wgpu::BindGroup)>,
}

pub struct Frame {
    picture: wgpu::Texture,
    window: wgpu::SurfaceTexture,
}

impl Frame {
    pub fn texture(&self) -> &wgpu::Texture {
        &self.picture
    }
}

/// Has to be called before the first window opens.
pub fn prepare() {}

impl Ground {
    pub fn new(window: &mut Window, _: &mut App) -> Result<(Gpu, Self)> {
        let mut about = wgpu::InstanceDescriptor::new_without_display_handle();
        about.backends = wgpu::Backends::DX12;
        // Otherwise it would cover GPUI's layer.
        about.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        let instance = wgpu::Instance::new(about);
        // SAFETY: the window stays longer than what's drawn in it.
        let surface = unsafe {
            let window = &*window;
            let target = wgpu::SurfaceTargetUnsafe::from_display_and_window(window, window)?;
            instance.create_surface_unsafe(target)?
        };
        let gpu = Gpu::of(instance, Some(&surface))?;
        let mut config = surface
            .get_default_config(&gpu.adapter, 1, 1)
            .context("this graphics card can't draw to the window")?;
        config.format = FORMAT;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)?.as_raw()
        else {
            bail!("that's no window");
        };
        let mut screen = Screen::new(handle.hwnd.get() as HWND);
        // So that it's there when the first photos are.
        screen.news();
        let proof = Proof::new(&gpu.device, &gpu.queue, None);
        let ground = Self {
            surface,
            config,
            screen,
            proof,
            picture: None,
        };
        Ok((gpu, ground))
    }

    /// What has to be in the window for it, below everything else.
    pub fn element(&self) -> Option<impl IntoElement + use<>> {
        None::<Empty>
    }

    fn picture(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> wgpu::Texture {
        if let Some((picture, _)) = &self.picture
            && (picture.width(), picture.height()) == (width, height)
        {
            return picture.clone();
        }
        let picture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ground"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let group = self.proof.of(&gpu.device, &picture);
        self.picture = Some((picture.clone(), group));
        picture
    }

    pub fn next(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> Next {
        if (width, height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&gpu.device, &self.config);
        }
        match self.screen.news() {
            News::Same => {}
            News::Later => return Next::Later,
            News::Other(table) => {
                self.proof = Proof::new(&gpu.device, &gpu.queue, table.as_ref());
                self.picture = None;
            }
        }
        let window = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Occluded => return Next::Unseen,
            wgpu::CurrentSurfaceTexture::Timeout => return Next::Later,
            _ => {
                self.surface.configure(&gpu.device, &self.config);
                return Next::Later;
            }
        };
        let picture = self.picture(gpu, (width, height));
        Next::Draw(Frame { picture, window })
    }

    /// Shows what was drawn.
    pub fn show(&mut self, gpu: &Gpu, frame: Frame) {
        let Some((_, group)) = &self.picture else {
            return;
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.proof.draw(&mut encoder, group, &frame.window.texture);
        gpu.queue.submit([encoder.finish()]);
        gpu.queue.present(frame.window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_says_what_its_screens_show() {
        let mut screen = Screen::new(null_mut());
        let started = Instant::now();
        let found = loop {
            match screen.news() {
                News::Other(found) => break found,
                News::Same => panic!("it was never asked"),
                News::Later => thread::sleep(Duration::from_millis(5)),
            }
        };
        assert!(started.elapsed() < PATIENCE, "nobody answered");
        // Nearly all of them are sRGB as far as anybody knows.
        assert!(found.is_none_or(|table| table.len() > 1000));
        assert!(matches!(screen.news(), News::Same));
    }
}
