use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHCreateMemStream, SIIGBF_ICONONLY,
};
use windows::core::{Error, HSTRING, Interface, Result};

const FILE_HEADER: usize = 14;
const INFO_HEADER: usize = 40;
const BIT_FIELDS: u32 = 3;

pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

pub fn with_image<T>(
    file: &[u8],
    action: impl FnOnce(&IWICImagingFactory, &IWICBitmapSource) -> Result<T>,
) -> Result<T> {
    unsafe {
        let factory = factory()?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(file)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        action(&factory, &decoder.GetFrame(0)?.cast()?)
    }
}

pub fn size(source: &IWICBitmapSource) -> Result<(u32, u32)> {
    let (mut width, mut height) = (0, 0);
    unsafe { source.GetSize(&mut width, &mut height)? };
    Ok((width, height))
}

pub fn fit((width, height): (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let zoom = (room.0 as f64 / width.max(1) as f64).min(room.1 as f64 / height.max(1) as f64);
    let side = |length: u32| ((length as f64 * zoom.min(1.0)).round() as u32).max(1);
    (side(width), side(height))
}

pub fn scaled(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    (width, height): (u32, u32),
) -> Result<Picture> {
    unsafe {
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(source, width, height, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0; width as usize * height as usize * 4];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok(Picture { width, height, pixels })
    }
}

pub fn png(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> Result<Vec<u8>> {
    unsafe {
        let stream = SHCreateMemStream(None).ok_or_else(Error::from_thread)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(Error::from_thread)?;
        frame.Initialize(None)?;
        let (width, height) = size(source)?;
        frame.SetSize(width, height)?;
        let mut format = source.GetPixelFormat()?;
        frame.SetPixelFormat(&mut format)?;
        frame.WriteSource(source, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;
        let mut state = STATSTG::default();
        stream.Stat(&mut state, STATFLAG_NONAME)?;
        let mut file = vec![0; state.cbSize as usize];
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        stream.Read(file.as_mut_ptr() as _, file.len() as u32, None).ok()?;
        Ok(file)
    }
}

pub fn icon(path: &str, side: u32) -> Result<Picture> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let side = side as i32;
        let bitmap = item.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY)?;
        let read = || {
            let factory = factory()?;
            let source: IWICBitmapSource = factory
                .CreateBitmapFromHBITMAP(
                    bitmap,
                    Default::default(),
                    WICBitmapUsePremultipliedAlpha,
                )?
                .cast()?;
            let size = size(&source)?;
            scaled(&factory, &source, size)
        };
        let picture = read();
        let _ = DeleteObject(bitmap.into());
        picture
    }
}

pub fn bmp_from_dib(dib: &[u8]) -> Option<Vec<u8>> {
    let number = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = number(0)? as usize;
    if header < INFO_HEADER {
        return None;
    }
    let depth = number(12)? >> 16;
    let masks = if header == INFO_HEADER && number(16)? == BIT_FIELDS { 12 } else { 0 };
    let colors = match number(32)? as usize {
        0 if depth <= 8 => 1 << depth,
        colors => colors,
    };
    let start = header.checked_add(masks)?.checked_add(colors.checked_mul(4)?)?;
    if start >= dib.len() {
        return None;
    }
    let mut file = Vec::with_capacity(FILE_HEADER + dib.len());
    file.extend(b"BM");
    file.extend(((FILE_HEADER + dib.len()) as u32).to_le_bytes());
    file.extend([0; 4]);
    file.extend(((FILE_HEADER + start) as u32).to_le_bytes());
    file.extend(dib);
    Some(file)
}

pub fn dib(picture: &Picture) -> Vec<u8> {
    let mut dib = Vec::with_capacity(INFO_HEADER + picture.pixels.len());
    dib.extend((INFO_HEADER as u32).to_le_bytes());
    dib.extend(picture.width.to_le_bytes());
    dib.extend(picture.height.to_le_bytes());
    dib.extend(1u16.to_le_bytes());
    dib.extend(32u16.to_le_bytes());
    dib.extend([0; 24]);
    for row in picture.pixels.chunks_exact(picture.width as usize * 4).rev() {
        for pixel in row.as_chunks::<4>().0 {
            let paper = 255 - pixel[3];
            dib.extend([pixel[0] + paper, pixel[1] + paper, pixel[2] + paper, 255]);
        }
    }
    dib
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    use super::*;

    fn sample() -> Picture {
        let pixels = [[0, 0, 255, 255], [0, 255, 0, 255], [255, 0, 0, 255], [0, 0, 0, 0]];
        Picture { width: 2, height: 2, pixels: pixels.concat() }
    }

    #[test]
    fn copied_image_survives_as_png() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let file = bmp_from_dib(&dib(&sample())).unwrap();
        let file = with_image(&file, png).unwrap();
        assert!(file.starts_with(b"\x89PNG"));
        let back =
            with_image(&file, |factory, image| scaled(factory, image, size(image)?)).unwrap();
        assert_eq!((back.width, back.height), (2, 2));
        assert_eq!(back.pixels[..12], sample().pixels[..12]);
        assert_eq!(back.pixels[12..], [255; 4]);
    }

    #[test]
    fn palette_and_masks_move_the_pixels() {
        let header = |depth: u16, compression: u32, colors: u32| {
            let mut dib = vec![0; 200];
            dib[0] = 40;
            dib[14..16].copy_from_slice(&depth.to_le_bytes());
            dib[16..20].copy_from_slice(&compression.to_le_bytes());
            dib[32..36].copy_from_slice(&colors.to_le_bytes());
            bmp_from_dib(&dib).map(|file| file[10])
        };
        assert_eq!(header(32, 0, 0), Some(54));
        assert_eq!(header(32, 3, 0), Some(66));
        assert_eq!(header(4, 0, 0), Some(118));
        assert_eq!(header(8, 0, 2), Some(62));
    }

    #[test]
    fn damaged_images_are_refused() {
        assert!(bmp_from_dib(&[]).is_none());
        assert!(bmp_from_dib(&[40, 0, 0, 0]).is_none());
        let mut huge = vec![0; 60];
        huge[0] = 40;
        huge[32..36].fill(255);
        assert!(bmp_from_dib(&huge).is_none());
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        assert!(with_image(b"not an image", |_, image| size(image)).is_err());
    }

    #[test]
    fn previews_keep_their_proportions() {
        assert_eq!(fit((1920, 1080), (128, 54)), (96, 54));
        assert_eq!(fit((4000, 10), (128, 54)), (128, 1));
        assert_eq!(fit((16, 16), (128, 54)), (16, 16));
    }

    #[test]
    fn folders_have_icons_and_missing_files_do_not() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let folder = std::env::temp_dir();
        assert_eq!(icon(folder.to_str().unwrap(), 32).unwrap().width, 32);
        assert!(icon("C:\\no such file 7f3a.txt", 32).is_err());
    }
}
