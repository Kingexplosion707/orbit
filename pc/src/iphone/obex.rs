//! Just enough OBEX to read and send messages over a Bluetooth socket.
use super::wait;
use windows::{
    core::{Error, Result, GUID, HSTRING},
    Devices::Bluetooth::{
        BluetoothCacheMode, BluetoothDevice,
        Rfcomm::{RfcommDeviceService, RfcommServiceId},
    },
    Networking::Sockets::{SocketProtectionLevel, StreamSocket},
    Storage::Streams::{DataReader, DataWriter, InputStreamOptions},
    Win32::Foundation::E_FAIL,
};

pub struct Obex {
    socket: StreamSocket,
    r: DataReader,
    w: DataWriter,
    id: [u8; 5],
    max: usize,
    _service: RfcommDeviceService,
}

pub fn header(id: u8, v: &[u8]) -> Vec<u8> {
    let mut b = vec![id];
    b.extend((v.len() as u16 + 3).to_be_bytes());
    b.extend(v);
    b
}

pub fn name(s: &str) -> Vec<u8> {
    header(1, &s.encode_utf16().chain(Some(0)).flat_map(u16::to_be_bytes).collect::<Vec<_>>())
}

pub fn kind(s: &str) -> Vec<u8> {
    header(0x42, &[s.as_bytes(), &[0]].concat())
}

/// (id, value) for each header; stops at the first malformed one.
fn headers(mut b: &[u8]) -> Vec<(u8, &[u8])> {
    let mut v = vec![];
    while let Some(&id) = b.first() {
        let (skip, end) = match id >> 6 {
            2 => (1, 2),
            3 => (1, 5),
            _ if b.len() >= 3 => (3, u16::from_be_bytes([b[1], b[2]]) as usize),
            _ => break,
        };
        if end < skip || end > b.len() {
            break;
        }
        v.push((id, &b[skip..end]));
        b = &b[end..];
    }
    v
}

impl Obex {
    pub fn open(device: &str, service: u32, target: GUID) -> Result<Self> {
        let d = wait!(BluetoothDevice::FromIdAsync(&HSTRING::from(device)), 10)?;
        let found = wait!(d.GetRfcommServicesForIdWithCacheModeAsync(&RfcommServiceId::FromShortId(service)?, BluetoothCacheMode::Uncached), 20)?;
        let s = found.Services()?.GetAt(0)?;
        let socket = StreamSocket::new()?;
        wait!(
            socket.ConnectWithProtectionLevelAsync(&s.ConnectionHostName()?, &s.ConnectionServiceName()?, SocketProtectionLevel::BluetoothEncryptionAllowNullAuthentication),
            20
        )?;
        let r = DataReader::CreateDataReader(&socket.InputStream()?)?;
        r.SetInputStreamOptions(InputStreamOptions::Partial)?;
        let w = DataWriter::CreateDataWriter(&socket.OutputStream()?)?;
        let mut o = Self { socket, r, w, id: [0xCB, 0, 0, 0, 0], max: 255, _service: s };
        let mut body = vec![0x10, 0, 0x20, 0];
        body.extend(header(0x46, &target.to_u128().to_be_bytes()));
        let (code, b) = o.call(0x80, &body)?;
        if code != 0xA0 || b.len() < 4 {
            return Err(Error::new(E_FAIL, "the phone refused the connection"));
        }
        o.max = (u16::from_be_bytes([b[2], b[3]]) as usize).clamp(255, 8192);
        if let Some((_, v)) = headers(&b[4..]).into_iter().find(|(i, v)| *i == 0xCB && v.len() == 4) {
            o.id[1..].copy_from_slice(v);
        }
        Ok(o)
    }

    fn read(&self, n: usize) -> Result<Vec<u8>> {
        while (self.r.UnconsumedBufferLength()? as usize) < n {
            if wait!(self.r.LoadAsync(8192), 20)? == 0 {
                return Err(Error::new(E_FAIL, "disconnected"));
            }
        }
        let mut v = vec![0; n];
        self.r.ReadBytes(&mut v)?;
        Ok(v)
    }

    fn call(&self, op: u8, body: &[u8]) -> Result<(u8, Vec<u8>)> {
        let mut p = vec![op];
        p.extend((body.len() as u16 + 3).to_be_bytes());
        p.extend(body);
        self.w.WriteBytes(&p)?;
        wait!(self.w.StoreAsync(), 20)?;
        let h = self.read(3)?;
        let n = (u16::from_be_bytes([h[1], h[2]]) as usize).max(3) - 3;
        Ok((h[0], self.read(n)?))
    }

    fn check(code: u8) -> Result<()> {
        if code & 0x7F == 0x20 { Ok(()) } else { Err(Error::new(E_FAIL, format!("the phone said {code:#x}"))) }
    }

    pub fn enter(&self, folder: &str) -> Result<()> {
        Self::check(self.call(0x85, &[&[2, 0], &self.id[..], &name(folder)].concat())?.0)
    }

    pub fn get(&self, heads: &[Vec<u8>]) -> Result<Vec<u8>> {
        let mut out = vec![];
        let mut ask = [&self.id[..], &heads.concat()].concat();
        loop {
            let (code, b) = self.call(0x83, &ask)?;
            for (i, v) in headers(&b) {
                if i == 0x48 || i == 0x49 {
                    out.extend(v);
                }
            }
            if code != 0x90 {
                Self::check(code)?;
                return Ok(out);
            }
            if out.len() > 16 << 20 {
                return Err(E_FAIL.into());
            }
            ask = self.id.to_vec();
        }
    }

    pub fn put(&self, heads: &[Vec<u8>], data: &[u8]) -> Result<()> {
        let first = [&self.id[..], &heads.concat()].concat();
        let room = self.max - first.len().min(self.max - 64) - 6;
        let parts: Vec<_> = data.chunks(room).collect();
        for (i, p) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            let lead = if i == 0 { &first[..] } else { &self.id[..] };
            let (code, _) = self.call(if last { 0x82 } else { 2 }, &[lead, &header(if last { 0x49 } else { 0x48 }, p)].concat())?;
            if last || code != 0x90 {
                return Self::check(code);
            }
        }
        Ok(())
    }
}

impl Drop for Obex {
    fn drop(&mut self) {
        let _ = self.socket.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_survive_rubbish() {
        let b = [&[0xCB, 0, 0, 0, 9][..], &header(0x49, b"hey")].concat();
        assert_eq!(headers(&b), vec![(0xCB, &[0, 0, 0, 9][..]), (0x49, &b"hey"[..])]);
        assert!(headers(&[0x49, 0, 1]).is_empty());
        assert!(headers(&[0x49, 255, 255, 1]).is_empty());
    }
}
