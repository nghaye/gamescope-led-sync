//! The strip: WLED realtime packets over UDP (SPEC §5), and PNG dumps.

use {
    crate::config::Wled,
    std::{
        fs::File,
        io::{self, Write},
        net::{SocketAddr, ToSocketAddrs, UdpSocket},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    },
};

// https://kno.wled.ge/interfaces/udp-realtime/
const DRGB: u8 = 2;
const DNRGB: u8 = 4;
const DRGB_LEDS: usize = 490;
const DNRGB_LEDS: usize = 489;

const KEEPALIVE: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(5);

fn packets(timeout_s: u8, colors: &[[u8; 3]]) -> Vec<Vec<u8>> {
    if colors.len() <= DRGB_LEDS {
        return vec![[&[DRGB, timeout_s], colors.as_flattened()].concat()];
    }
    colors
        .chunks(DNRGB_LEDS)
        .enumerate()
        .map(|(i, chunk)| {
            let [high, low] = ((i * DNRGB_LEDS) as u16).to_be_bytes();
            [&[DNRGB, timeout_s, high, low], chunk.as_flattened()].concat()
        })
        .collect()
}

type Connection = Result<(UdpSocket, SocketAddr), String>;

fn connect(host: &str, port: u16) -> Connection {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot find {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("cannot find {host}"))?;
    let any = if addr.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let socket = UdpSocket::bind(any).map_err(|e| format!("cannot open a UDP socket: {e}"))?;
    Ok((socket, addr))
}

/// Drives the strip. Failures are kept in `error` and retried: the daemon
/// never stops because of WLED.
pub struct Strip {
    dry_run: bool,
    endpoint: (Option<String>, u16),
    link: Option<(UdpSocket, SocketAddr)>,
    /// A name lookup can block for seconds, so it runs aside.
    pending: Option<mpsc::Receiver<Connection>>,
    retry_at: Instant,
    pub error: Option<String>,
    /// Longest length sent since the strip was taken. LEDs that leave the
    /// layout must be sent as black.
    longest: usize,
    last: Vec<Vec<u8>>,
    last_at: Instant,
}

impl Strip {
    pub fn new(dry_run: bool) -> Strip {
        Strip {
            dry_run,
            endpoint: (None, 0),
            link: None,
            pending: None,
            retry_at: Instant::now(),
            error: None,
            longest: 0,
            last: Vec::new(),
            last_at: Instant::now(),
        }
    }

    pub fn is_active(&self) -> bool {
        !self.last.is_empty()
    }

    fn update_link(&mut self, wled: &Wled) {
        let endpoint = (wled.host.clone(), wled.port);
        if endpoint != self.endpoint {
            self.release(); // the previous controller
            self.endpoint = endpoint;
            self.link = None;
            self.pending = None;
            self.error = None;
            self.retry_at = Instant::now();
        }
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(Ok(link)) => {
                    tracing::info!("sending to WLED at {}", link.1);
                    self.link = Some(link);
                    self.error = None;
                    self.pending = None;
                },
                Ok(Err(e)) => {
                    if self.error.as_ref() != Some(&e) {
                        tracing::warn!("{e}");
                    }
                    self.error = Some(e);
                    self.pending = None;
                    self.retry_at = Instant::now() + RETRY;
                },
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => {},
            }
        } else if self.link.is_none()
            && !self.dry_run
            && Instant::now() >= self.retry_at
            && let (Some(host), port) = self.endpoint.clone()
        {
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            thread::spawn(move || tx.send(connect(&host, port)));
        }
    }

    pub fn show(&mut self, wled: &Wled, colors: &[[u8; 3]]) {
        self.update_link(wled);
        let Some((socket, addr)) = &self.link else {
            return;
        };
        self.longest = self.longest.max(colors.len());
        let mut padded = colors.to_vec();
        padded.resize(self.longest, [0; 3]);
        let packets = packets(wled.timeout_s, &padded);
        if packets == self.last && self.last_at.elapsed() < KEEPALIVE {
            return;
        }
        for packet in &packets {
            // Fire and forget: the next tick repairs a lost packet.
            let _ = socket.send_to(packet, addr);
        }
        self.last = packets;
        self.last_at = Instant::now();
    }

    /// Give the strip back to WLED at once. Repeated because UDP loses packets.
    pub fn release(&mut self) {
        if self.is_active()
            && let Some((socket, addr)) = &self.link
        {
            for _ in 0..3 {
                let _ = socket.send_to(&[DRGB, 0], addr);
            }
        }
        self.last.clear();
        self.longest = 0;
    }
}

/// Minimal PNG writer, 8-bit RGB: the zlib stream uses stored blocks, which
/// every reader accepts.
pub fn write_png(path: &str, width: usize, height: usize, rgb: &[u8]) -> io::Result<()> {
    let mut raw = Vec::with_capacity(height * (1 + width * 3));
    for row in rgb.chunks(width * 3) {
        raw.push(0); // no filter
        raw.extend_from_slice(row);
    }
    let mut idat = vec![0x78, 0x01];
    let blocks = raw.chunks(65535).count();
    for (i, block) in raw.chunks(65535).enumerate() {
        idat.push((i + 1 == blocks) as u8);
        idat.extend_from_slice(&(block.len() as u16).to_le_bytes());
        idat.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        idat.extend_from_slice(block);
    }
    idat.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);

    let mut file = File::create(path)?;
    file.write_all(b"\x89PNG\r\n\x1a\n")?;
    for (tag, data) in [
        (b"IHDR", ihdr.as_slice()),
        (b"IDAT", idat.as_slice()),
        (b"IEND", &[]),
    ] {
        file.write_all(&(data.len() as u32).to_be_bytes())?;
        file.write_all(tag)?;
        file.write_all(data)?;
        let crc = crc32(crc32(u32::MAX, tag), data) ^ u32::MAX;
        file.write_all(&crc.to_be_bytes())?;
    }
    Ok(())
}

fn crc32(seed: u32, data: &[u8]) -> u32 {
    data.iter().fold(seed, |crc, &byte| {
        (0..8).fold(crc ^ byte as u32, |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

fn adler32(data: &[u8]) -> u32 {
    let (a, b) = data.iter().fold((1u32, 0u32), |(a, b), &byte| {
        let a = (a + byte as u32) % 65521;
        (a, (b + a) % 65521)
    });
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_strips_fit_one_drgb_packet() {
        assert_eq!(
            packets(5, &[[10, 20, 30], [40, 50, 60]]),
            [[2, 5, 10, 20, 30, 40, 50, 60]]
        );
        assert_eq!(packets(2, &vec![[0; 3]; 490]).len(), 1);
    }

    #[test]
    fn long_strips_use_numbered_packets() {
        let mut colors = vec![[0; 3]; 1000];
        colors[489] = [7, 8, 9];
        let packets = packets(2, &colors);
        assert_eq!(packets.len(), 3);
        assert_eq!(packets[0][..4], [4, 2, 0, 0]);
        // 489 = 0x01E9, 978 = 0x03D2
        assert_eq!(packets[1][..7], [4, 2, 0x01, 0xE9, 7, 8, 9]);
        assert_eq!(packets[2][..4], [4, 2, 0x03, 0xD2]);
        assert_eq!(packets[2].len(), 4 + 22 * 3);
    }

    #[test]
    fn strip_life_cycle() {
        let wled = UdpSocket::bind("127.0.0.1:0").unwrap();
        wled.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let target = Wled {
            host: Some("127.0.0.1".into()),
            port: wled.local_addr().unwrap().port(),
            timeout_s: 2,
        };
        let receive = || {
            let mut buffer = [0; 2048];
            wled.recv(&mut buffer).ok().map(|n| buffer[..n].to_vec())
        };
        let mut strip = Strip::new(false);
        while !strip.is_active() {
            strip.show(&target, &[[1; 3], [2; 3], [3; 3]]);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(receive().unwrap(), [2, 2, 1, 1, 1, 2, 2, 2, 3, 3, 3]);

        strip.show(&target, &[[1; 3], [2; 3], [3; 3]]);
        assert_eq!(receive(), None, "an unchanged strip is not sent again");

        strip.show(&target, &[[1; 3]]);
        assert_eq!(
            receive().unwrap(),
            [2, 2, 1, 1, 1, 0, 0, 0, 0, 0, 0],
            "LEDs that left the layout turn off"
        );

        strip.release();
        for _ in 0..3 {
            assert_eq!(receive().unwrap(), [2, 0]);
        }
        strip.release();
        assert_eq!(receive(), None, "released once");
    }

    #[test]
    fn dry_run_never_connects() {
        let mut strip = Strip::new(true);
        let target = Wled {
            host: Some("127.0.0.1".into()),
            ..Wled::default()
        };
        strip.show(&target, &[[1; 3]]);
        assert!(strip.pending.is_none() && !strip.is_active());
    }

    // Published check values of both algorithms.
    #[test]
    fn checksums() {
        assert_eq!(crc32(u32::MAX, b"123456789") ^ u32::MAX, 0xCBF4_3926);
        assert_eq!(adler32(b"123456789"), 0x091E_01DE);
    }

    #[test]
    fn png_header() {
        let path = std::env::temp_dir().join(format!("gls-{}.png", std::process::id()));
        write_png(path.to_str().unwrap(), 3, 2, &[0; 18]).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(bytes[16..26], [0, 0, 0, 3, 0, 0, 0, 2, 8, 2]);
    }
}
