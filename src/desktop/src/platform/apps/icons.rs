//! 复用 V1 双背景 HICON 绘制与面积重采样。打包应用使用 Shell 的图标位图。
use std::{os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows::{
    Win32::{
        Foundation::SIZE,
        UI::Shell::{IShellItem, IShellItemImageFactory, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY},
    },
    core::Interface,
};
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

struct Raster {
    side: usize,
    rgba: Vec<u8>,
}

pub(super) fn extract(path: &Path, index: i32, size: usize) -> Option<Vec<u8>> {
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    [256, 128, 64, 48, 32]
        .into_iter()
        .find_map(|n| draw(&native_icon(&path, index, n)?, n))
        .map(|image| image.fit(size))
}

pub(super) fn stock(id: windows::Win32::UI::Shell::SHSTOCKICONID, size: usize) -> Option<Vec<u8>> {
    use windows::Win32::UI::Shell::{
        SHGSI_ICON, SHGSI_LARGEICON, SHGetStockIconInfo, SHSTOCKICONINFO,
    };
    let mut info = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    // 只向系统请求固定的库存图标 ID。没有传入快捷方式、目标或未经验证的资源路径。
    unsafe { SHGetStockIconInfo(id, SHGSI_ICON | SHGSI_LARGEICON, &mut info) }.ok()?;
    if info.hIcon.is_invalid() {
        return None;
    }
    let icon = NativeIcon(info.hIcon.0);
    let side = unsafe { GetSystemMetrics(SM_CXICON) }.clamp(16, 256);
    Some(draw(&icon, side)?.fit(size))
}

pub(super) fn package(item: &IShellItem, size: usize) -> Option<Vec<u8>> {
    let factory: IShellItemImageFactory = item.cast().ok()?;
    let bitmap = unsafe {
        factory
            .GetImage(
                SIZE { cx: 256, cy: 256 },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?
    };
    let image = read_bitmap(bitmap.0);
    unsafe { DeleteObject(bitmap.0) };
    Some(image?.fit(size))
}

fn read_bitmap(bitmap: HBITMAP) -> Option<Raster> {
    let mut description: BITMAP = Default::default();
    unsafe {
        if GetObjectW(
            bitmap,
            size_of::<BITMAP>() as i32,
            (&mut description as *mut BITMAP).cast(),
        ) == 0
        {
            return None;
        }
    }
    let side = description.bmWidth;
    if side != description.bmHeight || !(1..=512).contains(&side) {
        return None;
    }
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    let mut info = dib(side);
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            side as u32,
            rgba.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteDC(dc);
        if rows != side {
            return None;
        }
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    rgba.as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[3] > 16)
        .then_some(Raster {
            side: side as usize,
            rgba,
        })
}

struct NativeIcon(HICON);
impl Drop for NativeIcon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}

fn native_icon(path: &[u16], index: i32, side: i32) -> Option<NativeIcon> {
    let mut h = null_mut();
    let n = unsafe {
        PrivateExtractIconsW(
            path.as_ptr(),
            index,
            side,
            side,
            &mut h,
            null_mut(),
            1,
            LR_DEFAULTCOLOR,
        )
    };
    if h.is_null() {
        return None;
    }
    (n == 1).then_some(NativeIcon(h))
}

fn dib(side: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            biHeight: -side,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn draw(icon: &NativeIcon, side: i32) -> Option<Raster> {
    let info = dib(side);
    // 位图仅在本线程使用。每次读回前等待 GDI 完成，先恢复原对象再释放位图。
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp);
        let paint = |fill: u8| {
            if old.is_null() || bits.is_null() {
                return None;
            }
            let bytes = (side * side * 4) as usize;
            std::ptr::write_bytes(bits.cast::<u8>(), fill, bytes);
            if DrawIconEx(dc, 0, 0, icon.0, side, side, 0, null_mut(), DI_NORMAL) == 0
                || GdiFlush() == 0
            {
                return None;
            }
            Some(std::slice::from_raw_parts(bits.cast::<u8>(), bytes).to_owned())
        };
        let dark = paint(0);
        let light = paint(255);
        if !old.is_null() {
            SelectObject(dc, old);
        }
        DeleteObject(bmp);
        DeleteDC(dc);
        let mut rgba = dark?;
        let mut opaque = 0;
        for (b, w) in rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(light?.as_chunks::<4>().0)
        {
            let a = 255 - w[1].saturating_sub(b[1]);
            b.swap(0, 2);
            for c in &mut b[0..3] {
                *c = (*c).min(a);
            }
            b[3] = a;
            if a > 16 {
                opaque += 1;
            }
        }
        // 透明空图或只有极少有效像素时改试下一来源，保留 SVG 兜底。
        (opaque > side * side / 100).then_some(Raster {
            side: side as usize,
            rgba,
        })
    }
}

impl Raster {
    // 对预乘像素按覆盖面积缩小，避免低 DPI 边缘发黑，或把透明空白计作黑色。
    fn fit(&self, target: usize) -> Vec<u8> {
        let n = self.side;
        let mut out = Vec::with_capacity(target * target * 4);
        for y in 0..target {
            let (top, bottom) = (y * n, (y + 1) * n);
            for x in 0..target {
                let (left, right) = (x * n, (x + 1) * n);
                let mut sum = [0usize; 4];
                for sy in top / target..bottom.div_ceil(target) {
                    let dy = bottom.min((sy + 1) * target) - top.max(sy * target);
                    for sx in left / target..right.div_ceil(target) {
                        let dx = right.min((sx + 1) * target) - left.max(sx * target);
                        let offset = (sy * n + sx) * 4;
                        for (i, v) in sum.iter_mut().enumerate() {
                            *v += self.rgba[offset + i] as usize * dx * dy;
                        }
                    }
                }
                // 仅最终写回时解除预乘，避免插值时污染透明边缘。
                let alpha = sum[3];
                let opacity = ((alpha + n * n / 2) / (n * n)) as u8;
                if opacity == 0 {
                    out.extend([0, 0, 0, 0]);
                } else {
                    out.extend(
                        sum[..3]
                            .iter()
                            .map(|v| ((v * 255 + alpha / 2) / alpha).min(255) as u8),
                    );
                    out.push(opacity);
                }
            }
        }
        out
    }
}

#[test]
fn semitransparent_edges_keep_straight_color() {
    let image = Raster {
        side: 2,
        rgba: vec![255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0],
    };
    assert_eq!(image.fit(1), [255, 0, 0, 128]);
    assert_eq!(&image.fit(3)[4..8], &[255, 0, 0, 128]);
}
