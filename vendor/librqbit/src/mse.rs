//! Torrent Enchanted addition: Message Stream Encryption, the "protocol encryption" other
//! clients speak. It hides the protocol from simple filters; it isn't strong secrecy, which
//! is why RC4, SHA-1 and arithmetic that isn't constant-time are fine here.

use std::{
    io::IoSliceMut,
    pin::Pin,
    sync::LazyLock,
    task::{Context, Poll, ready},
    time::Duration,
};

use anyhow::{Context as _, bail};
use librqbit_core::hash_id::Id20;
use sha1w::{ISha1, Sha1};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{
    type_aliases::{BoxAsyncReadVectored, BoxAsyncWrite},
    vectored_traits::AsyncReadVectored,
};

/// The whole exchange must finish in this time.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10);
const PLAIN: u32 = 1;
const RC4: u32 = 2;
const MAX_PAD: usize = 512;
const PLAIN_START: &[u8; 20] = b"\x13BitTorrent protocol";

// ---------- Diffie-Hellman over the protocol's fixed 768-bit prime ----------
type U768 = [u64; 12]; // least significant first

const P: U768 = [
    0x0000000000090563,
    0xF44C42E9A63A3621,
    0xE485B576625E7EC6,
    0x4FE1356D6D51C245,
    0x302B0A6DF25F1437,
    0xEF9519B3CD3A431B,
    0x514A08798E3404DD,
    0x020BBEA63B139B22,
    0x29024E088A67CC74,
    0xC4C6628B80DC1CD1,
    0xC90FDAA22168C234,
    0xFFFFFFFFFFFFFFFF,
];

fn sub_p(a: &mut U768) {
    let mut borrow = false;
    for (x, p) in a.iter_mut().zip(P) {
        let (v, b1) = x.overflowing_sub(p);
        let (v, b2) = v.overflowing_sub(borrow as u64);
        *x = v;
        borrow = b1 | b2;
    }
}

fn at_least_p(a: &U768) -> bool {
    a.iter().rev().cmp(P.iter().rev()).is_ge()
}

/// Montgomery product: a * b / 2^768 mod P.
fn mul(a: &U768, b: &U768) -> U768 {
    static N0: LazyLock<u64> = LazyLock::new(|| {
        // Newton's method: each round doubles the correct low bits.
        let inv = (0..6).fold(1u64, |x, _| {
            x.wrapping_mul(2u64.wrapping_sub(P[0].wrapping_mul(x)))
        });
        inv.wrapping_neg()
    });
    let mut t = [0u64; 14];
    for &x in a {
        let mut carry = 0u128;
        for j in 0..12 {
            carry += t[j] as u128 + x as u128 * b[j] as u128;
            t[j] = carry as u64;
            carry >>= 64;
        }
        carry += t[12] as u128;
        t[12] = carry as u64;
        t[13] = (carry >> 64) as u64;

        let m = t[0].wrapping_mul(*N0);
        let mut carry = (t[0] as u128 + m as u128 * P[0] as u128) >> 64;
        for j in 1..12 {
            carry += t[j] as u128 + m as u128 * P[j] as u128;
            t[j - 1] = carry as u64;
            carry >>= 64;
        }
        carry += t[12] as u128;
        t[11] = carry as u64;
        t[12] = t[13] + (carry >> 64) as u64;
    }
    let mut out: U768 = t[..12].try_into().unwrap();
    if t[12] != 0 || at_least_p(&out) {
        sub_p(&mut out);
    }
    out
}

/// base ^ exp mod P, everything big-endian as on the wire.
fn pow(base: &[u8; 96], exp: &[u8]) -> [u8; 96] {
    /// 2^1536 mod P, which turns a number into Montgomery form.
    static R2: LazyLock<U768> = LazyLock::new(|| {
        let mut r = [0u64; 12];
        r[0] = 1;
        for _ in 0..1536 {
            let mut carry = 0;
            for x in &mut r {
                (*x, carry) = (*x << 1 | carry, *x >> 63);
            }
            if carry != 0 || at_least_p(&r) {
                sub_p(&mut r);
            }
        }
        r
    });
    let mut one = [0u64; 12];
    one[0] = 1;
    let mut b = [0u64; 12];
    for (x, bytes) in b.iter_mut().rev().zip(base.chunks_exact(8)) {
        *x = u64::from_be_bytes(bytes.try_into().unwrap());
    }
    let b = mul(&b, &R2);
    let mut r = mul(&one, &R2);
    for byte in exp {
        for bit in (0..8).rev() {
            r = mul(&r, &r);
            if byte >> bit & 1 == 1 {
                r = mul(&r, &b);
            }
        }
    }
    let r = mul(&r, &one);
    let mut out = [0u8; 96];
    for (bytes, x) in out.chunks_exact_mut(8).zip(r.iter().rev()) {
        bytes.copy_from_slice(&x.to_be_bytes());
    }
    out
}

struct Keys {
    private: [u8; 20],
    public: [u8; 96],
}

impl Keys {
    fn new() -> Self {
        let private: [u8; 20] = rand::random();
        let mut two = [0u8; 96];
        two[95] = 2;
        Self {
            public: pow(&two, &private),
            private,
        }
    }

    /// Our public key followed by random padding.
    fn hello(&self) -> Vec<u8> {
        let pad = rand::random::<u16>() as usize % (MAX_PAD + 1);
        let mut out = self.public.to_vec();
        out.extend((0..pad).map(|_| rand::random::<u8>()));
        out
    }
}

fn hash(parts: &[&[u8]]) -> [u8; 20] {
    let mut h = Sha1::new();
    for p in parts {
        h.update(p);
    }
    h.finish()
}

fn xor(a: [u8; 20], b: [u8; 20]) -> [u8; 20] {
    std::array::from_fn(|i| a[i] ^ b[i])
}

// ---------- the cipher and the streams it wraps ----------
struct Rc4 {
    s: [u8; 256],
    i: u8,
    j: u8,
}

impl Rc4 {
    fn new(name: &[u8], secret: &[u8; 96], skey: &Id20) -> Self {
        let key = hash(&[name, secret, &skey.0]);
        let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
        let mut j = 0u8;
        for i in 0..256 {
            j = j.wrapping_add(s[i]).wrapping_add(key[i % 20]);
            s.swap(i, j as usize);
        }
        let mut c = Self { s, i: 0, j: 0 };
        c.apply(&mut [0; 1024]); // the protocol throws the first 1024 bytes away
        c
    }

    fn apply(&mut self, data: &mut [u8]) {
        for b in data {
            self.i = self.i.wrapping_add(1);
            let x = self.s[self.i as usize];
            self.j = self.j.wrapping_add(x);
            let y = self.s[self.j as usize];
            self.s[self.i as usize] = y;
            self.s[self.j as usize] = x;
            *b ^= self.s[x.wrapping_add(y) as usize];
        }
    }
}

/// Hands out `prefix` first, then what comes from the socket, decrypted if there's a key.
struct Reader {
    inner: BoxAsyncReadVectored,
    prefix: std::io::Cursor<Vec<u8>>,
    key: Option<Rc4>,
}

impl AsyncReadVectored for Reader {
    fn poll_read_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        vec: &mut [IoSliceMut<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        let n = std::io::Read::read_vectored(&mut this.prefix, vec)?;
        if n > 0 {
            return Poll::Ready(Ok(n));
        }
        let n = ready!(Pin::new(&mut this.inner).poll_read_vectored(cx, vec))?;
        if let Some(key) = &mut this.key {
            let mut left = n;
            for part in vec {
                let len = part.len().min(left);
                key.apply(&mut part[..len]);
                left -= len;
            }
        }
        Poll::Ready(Ok(n))
    }
}

impl AsyncRead for Reader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let n = ready!(
            self.poll_read_vectored(cx, &mut [IoSliceMut::new(buf.initialize_unfilled())])
        )?;
        buf.advance(n);
        Poll::Ready(Ok(()))
    }
}

struct Writer {
    inner: BoxAsyncWrite,
    key: Rc4,
    /// Encrypted but not taken by the socket yet: always the start of what the caller will
    /// pass next, because it only ever hears about the bytes the socket took.
    waiting: Vec<u8>,
}

impl AsyncWrite for Writer {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if this.waiting.is_empty() {
            this.waiting.extend_from_slice(buf);
            this.key.apply(&mut this.waiting);
        }
        let n = ready!(Pin::new(&mut this.inner).poll_write(cx, &this.waiting))?;
        this.waiting.drain(..n);
        Poll::Ready(Ok(n))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

// ---------- the handshake ----------
type Streams = (BoxAsyncReadVectored, BoxAsyncWrite);

/// Skip the other side's random padding, up to and including `mark`.
async fn find(read: &mut BoxAsyncReadVectored, mark: &[u8]) -> anyhow::Result<()> {
    let mut seen = vec![0; mark.len()];
    read.read_exact(&mut seen).await?;
    for _ in 0..MAX_PAD {
        if seen == mark {
            return Ok(());
        }
        seen.remove(0);
        seen.push(read.read_u8().await?);
    }
    if seen == mark {
        return Ok(());
    }
    bail!("the peer doesn't speak encryption")
}

async fn read_secret<const N: usize>(
    read: &mut BoxAsyncReadVectored,
    key: &mut Rc4,
) -> anyhow::Result<[u8; N]> {
    let mut out = [0; N];
    read.read_exact(&mut out).await?;
    key.apply(&mut out);
    Ok(out)
}

/// A length, then that many bytes.
async fn read_block(
    read: &mut BoxAsyncReadVectored,
    key: &mut Rc4,
    len: [u8; 2],
    max: usize,
) -> anyhow::Result<Vec<u8>> {
    let len = u16::from_be_bytes(len) as usize;
    if len > max {
        bail!("bad encryption handshake");
    }
    let mut out = vec![0; len];
    read.read_exact(&mut out).await?;
    key.apply(&mut out);
    Ok(out)
}

fn finish(
    read: BoxAsyncReadVectored,
    write: BoxAsyncWrite,
    keys: Option<(Rc4, Rc4)>,
    prefix: Vec<u8>,
) -> Streams {
    let prefix = std::io::Cursor::new(prefix);
    match keys {
        Some((incoming, outgoing)) => {
            crate::tuning::ENCRYPTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (
                Box::new(Reader {
                    inner: read,
                    prefix,
                    key: Some(incoming),
                }),
                Box::new(Writer {
                    inner: write,
                    key: outgoing,
                    waiting: vec![],
                }),
            )
        }
        None => (
            Box::new(Reader {
                inner: read,
                prefix,
                key: None,
            }),
            write,
        ),
    }
}

/// Our side of a connection we opened.
pub(crate) async fn connect(
    mut read: BoxAsyncReadVectored,
    mut write: BoxAsyncWrite,
    skey: Id20,
    require: bool,
) -> anyhow::Result<Streams> {
    let keys = Keys::new();
    write.write_all(&keys.hello()).await?;
    let mut theirs = [0; 96];
    read.read_exact(&mut theirs).await?;
    let secret = pow(&theirs, &keys.private);
    let mut outgoing = Rc4::new(b"keyA", &secret, &skey);
    let mut incoming = Rc4::new(b"keyB", &secret, &skey);

    let offer = if require { RC4 } else { RC4 | PLAIN };
    let mut msg = hash(&[b"req1", &secret]).to_vec();
    msg.extend(xor(hash(&[b"req2", &skey.0]), hash(&[b"req3", &secret])));
    let mut hidden = [0; 16]; // 8 zero bytes, the offer, no padding, no early data
    hidden[8..12].copy_from_slice(&offer.to_be_bytes());
    outgoing.apply(&mut hidden);
    msg.extend(hidden);
    write.write_all(&msg).await?;

    let mut zeros = [0; 8];
    incoming.apply(&mut zeros);
    find(&mut read, &zeros).await?;
    let [a, b, c, d, len @ ..] = read_secret::<6>(&mut read, &mut incoming).await?;
    read_block(&mut read, &mut incoming, len, MAX_PAD).await?;
    let keys = match u32::from_be_bytes([a, b, c, d]) {
        RC4 => Some((incoming, outgoing)),
        PLAIN if !require => None,
        _ => bail!("the peer picked an encryption we didn't offer"),
    };
    Ok(finish(read, write, keys, vec![]))
}

/// The other side of a connection someone opened to us: plain or encrypted, whichever it is.
pub(crate) async fn accept(
    mut read: BoxAsyncReadVectored,
    mut write: BoxAsyncWrite,
    torrents: &[Id20],
    require: bool,
) -> anyhow::Result<Streams> {
    let mut theirs = [0; 96];
    read.read_exact(&mut theirs[..20]).await?;
    if &theirs[..20] == PLAIN_START {
        if require {
            bail!("the connection isn't encrypted");
        }
        return Ok(finish(read, write, None, PLAIN_START.to_vec()));
    }
    read.read_exact(&mut theirs[20..]).await?;
    let keys = Keys::new();
    let secret = pow(&theirs, &keys.private);
    write.write_all(&keys.hello()).await?;

    find(&mut read, &hash(&[b"req1", &secret])).await?;
    let mut which = [0; 20];
    read.read_exact(&mut which).await?;
    let which = xor(which, hash(&[b"req3", &secret]));
    let skey = torrents
        .iter()
        .find(|t| hash(&[b"req2", &t.0]) == which)
        .context("encrypted connection for a torrent we don't have")?;
    let mut incoming = Rc4::new(b"keyA", &secret, skey);
    let mut outgoing = Rc4::new(b"keyB", &secret, skey);

    let head = read_secret::<14>(&mut read, &mut incoming).await?;
    if head[..8] != [0; 8] {
        bail!("bad encryption handshake");
    }
    let offer = u32::from_be_bytes(head[8..12].try_into().unwrap());
    let pad = [head[12], head[13]];
    read_block(&mut read, &mut incoming, pad, MAX_PAD).await?;
    let len = read_secret::<2>(&mut read, &mut incoming).await?;
    let early = read_block(&mut read, &mut incoming, len, u16::MAX as usize).await?;

    let pick = if offer & RC4 != 0 {
        RC4
    } else if offer & PLAIN != 0 && !require {
        PLAIN
    } else {
        bail!("no encryption both sides accept")
    };
    let mut reply = [0; 14];
    reply[8..12].copy_from_slice(&pick.to_be_bytes());
    outgoing.apply(&mut reply);
    write.write_all(&reply).await?;
    let keys = (pick == RC4).then_some((incoming, outgoing));
    Ok(finish(read, write, keys, early))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectored_traits::AsyncReadVectoredIntoCompat;

    fn pair(size: usize) -> (Streams, Streams) {
        let side = |s| {
            let (r, w) = tokio::io::split(s);
            let r: BoxAsyncReadVectored = Box::new(r.into_vectored_compat());
            let w: BoxAsyncWrite = Box::new(w);
            (r, w)
        };
        let (a, b) = tokio::io::duplex(size);
        (side(a), side(b))
    }

    #[test]
    fn powers_match_a_known_value() {
        let mut two = [0; 96];
        two[95] = 2;
        let exp: Vec<u8> = (1..21).collect();
        let hex = "96e112dab29e8c5272accb9b17b26887ce54a144a4e3b697c7d159b7a817e556b0918db2b4c658e02a87f7e5fb14b18a553e084cbf3dad2d30f16596ccb982d406258c61b30c5c1dae2ddc60bdbd48d79896312aad63238c39e1a633821eb693";
        assert_eq!(hex::encode(pow(&two, &exp)), hex);
    }

    #[tokio::test]
    async fn both_sides_agree_and_data_survives_small_writes() {
        // A small pipe forces partial writes, where the cipher could get out of step. It still
        // holds a whole hello (608 bytes), as every real socket does.
        for require in [false, true] {
            let ((ar, aw), (br, bw)) = pair(613);
            let us = Id20::new([7; 20]);
            let torrents = [Id20::new([1; 20]), us];
            let (a, b) = tokio::join!(connect(ar, aw, us, require), accept(br, bw, &torrents, require));
            let ((mut ar, mut aw), (mut br, mut bw)) = (a.unwrap(), b.unwrap());
            let data: Vec<u8> = (0..100_000u32).map(|x| (x * 7 >> 3) as u8).collect();
            let (mut got_a, mut got_b) = (vec![0; data.len()], vec![0; data.len()]);
            let (r1, r2, r3, r4) = tokio::join!(
                aw.write_all(&data),
                bw.write_all(&data),
                ar.read_exact(&mut got_a),
                br.read_exact(&mut got_b)
            );
            (r1.unwrap(), r2.unwrap(), r3.unwrap(), r4.unwrap());
            assert!(got_a == data && got_b == data);
        }
    }

    #[tokio::test]
    async fn plain_connections_pass_unless_encryption_is_required() {
        for require in [false, true] {
            let ((_ar, mut aw), (br, bw)) = pair(200);
            let hello = [&PLAIN_START[..], &[9; 48]].concat();
            aw.write_all(&hello).await.unwrap();
            let result = accept(br, bw, &[], require).await;
            assert_eq!(result.is_err(), require);
            if let Ok((mut r, _w)) = result {
                let mut got = [0; 68];
                r.read_exact(&mut got).await.unwrap();
                assert_eq!(got[..], hello[..]);
            }
        }
    }
}
