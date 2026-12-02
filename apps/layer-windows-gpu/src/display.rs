use layer_render_wgpu::SdrSurfaceColor;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::core::Interface;

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub hdr: bool,
    pub peak_nits: f32,
    pub headroom: f32,
    pub name: String,
    pub error: Option<String>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            hdr: false,
            peak_nits: 0.0,
            headroom: 1.0,
            name: String::new(),
            error: None,
        }
    }
}

impl Display {
    pub fn reported(hdr: bool, peak_nits: f32, name: String) -> Self {
        let valid_peak = peak_nits.is_finite() && peak_nits > 0.0;
        Self {
            hdr: hdr && valid_peak,
            peak_nits: if valid_peak { peak_nits } else { 0.0 },
            headroom: if hdr && valid_peak {
                (peak_nits / layer_core::color::hdr::REFERENCE_WHITE_NITS).clamp(1.0, 100.0)
            } else {
                1.0
            },
            name,
            error: None,
        }
    }

    pub fn hdr_encoding(&self) -> Option<SdrSurfaceColor> {
        self.hdr.then_some(SdrSurfaceColor::WindowsScrgb)
    }
}

#[derive(Default)]
pub struct DisplayProbe {
    factory: Option<IDXGIFactory1>,
    monitor: Option<usize>,
    display: Display,
    pub adapter_luid: Option<(u32, i32)>,
}

impl DisplayProbe {
    pub fn poll(&mut self, window: usize) -> &Display {
        let monitor = (window != 0)
            .then(|| unsafe { MonitorFromWindow(HWND(window as *mut _), MONITOR_DEFAULTTONEAREST) })
            .filter(|m| !m.is_invalid());
        self.poll_monitor(monitor)
    }

    fn poll_monitor(&mut self, monitor: Option<HMONITOR>) -> &Display {
        let monitor_key = monitor.map(|m| m.0 as usize);
        let current = self
            .factory
            .as_ref()
            .is_some_and(|factory| unsafe { factory.IsCurrent() }.as_bool());
        if current
            && monitor_key.is_some()
            && monitor_key == self.monitor
            && self.display.error.is_none()
        {
            return &self.display;
        }
        if !current {
            self.factory = None;
        }
        self.monitor = monitor_key;
        self.adapter_luid = None;
        self.display = self.read().unwrap_or_else(|error| Display {
            error: Some(error),
            ..Default::default()
        });
        &self.display
    }

    fn read(&mut self) -> Result<Display, String> {
        let monitor = self.monitor.ok_or("Display window is unavailable")?;
        let factory = match self.factory.clone() {
            Some(factory) => factory,
            None => self
                .factory
                .insert(
                    unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }
                        .map_err(|e| e.to_string())?,
                )
                .clone(),
        };
        let mut adapter_index = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_index) } {
            adapter_index += 1;
            let mut output_index = 0;
            while let Ok(output) = unsafe { adapter.EnumOutputs(output_index) } {
                output_index += 1;
                let desc = unsafe { output.GetDesc() }.map_err(|e| e.to_string())?;
                if desc.Monitor.0 as usize != monitor {
                    continue;
                }
                let luid = unsafe { adapter.GetDesc1() }
                    .map_err(|e| e.to_string())?
                    .AdapterLuid;
                self.adapter_luid = Some((luid.LowPart, luid.HighPart));
                let output6: IDXGIOutput6 = output.cast().map_err(|e| e.to_string())?;
                let desc1 = unsafe { output6.GetDesc1() }.map_err(|e| e.to_string())?;
                let end = desc1
                    .DeviceName
                    .iter()
                    .position(|&unit| unit == 0)
                    .unwrap_or(desc1.DeviceName.len());
                return Ok(Display::reported(
                    desc1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                    desc1.MaxLuminance,
                    String::from_utf16_lossy(&desc1.DeviceName[..end]),
                ));
            }
        }
        Err("No current DXGI output".into())
    }
}
