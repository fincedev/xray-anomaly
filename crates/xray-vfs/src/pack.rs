//! Independently compressed blocks for AnomalyRS game archives.
//!
//! The index ends in a stock X-Ray file table whose offsets address the
//! decompressed block stream. Legacy archive names and mount order still apply.

use std::collections::VecDeque;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use xz2::read::XzDecoder;
use xz2::stream::Stream;
use xz2::write::XzEncoder;
use zstd::bulk;
use zstd::zstd_safe::CParameter;

use crate::archive::{ArchiveEntry, ArchiveHeader, MountedArchive, VfsError};

const MAGIC: &[u8; 8] = b"XRPACK01";
const HEADER_SIZE: usize = 16;
const BLOCK_SIZE: usize = 16 * 1024 * 1024;
const MAX_XZ_MEMORY: u64 = 64 * 1024 * 1024;
const CACHED_BLOCKS: usize = 4;
static NEXT_PACK_ID: AtomicU64 = AtomicU64::new(0);
static BLOCK_CACHE: Mutex<VecDeque<CachedBlock>> = Mutex::new(VecDeque::new());

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Codec {
    Stored,
    Zstd,
    Xz,
    ZstdDds,
}

impl Codec {
    fn from_byte(value: u8) -> Result<Self, VfsError> {
        match value {
            0 => Ok(Self::Stored),
            1 => Ok(Self::Zstd),
            2 => Ok(Self::Xz),
            3 => Ok(Self::ZstdDds),
            _ => Err(VfsError::CorruptedData),
        }
    }

    fn decode(self, packed: &[u8], size: usize) -> Result<Vec<u8>, VfsError> {
        let mut bytes = match self {
            Self::Stored => packed.to_vec(),
            Self::Zstd | Self::ZstdDds => bulk::decompress(packed, size)?,
            Self::Xz => {
                let stream = Stream::new_stream_decoder(MAX_XZ_MEMORY, 0)
                    .map_err(|err| VfsError::Io(err.to_string()))?;
                let mut reader = XzDecoder::new_stream(packed, stream);
                let mut output = vec![0; size];
                reader.read_exact(&mut output)?;
                if reader.read(&mut [0; 1])? != 0 {
                    return Err(VfsError::CorruptedData);
                }
                output
            }
        };
        if bytes.len() != size {
            return Err(VfsError::CorruptedData);
        }
        if self == Self::ZstdDds {
            bytes = reorder_dds(&bytes, true).ok_or(VfsError::CorruptedData)?;
        }
        Ok(bytes)
    }
}

struct Block {
    packed_start: usize,
    start: usize,
    stored_len: usize,
    len: usize,
    codec: Codec,
}

struct CachedBlock {
    pack: u64,
    block: usize,
    data: Arc<Vec<u8>>,
}

pub(crate) struct PackIndex {
    id: u64,
    blocks: Vec<Block>,
    len: usize,
}

impl PackIndex {
    pub(crate) fn is_pack(data: &[u8]) -> bool {
        data.starts_with(MAGIC)
    }

    pub(crate) fn open(data: &[u8]) -> Result<(Self, &[u8]), VfsError> {
        let index_offset = data.get(8..HEADER_SIZE).ok_or(VfsError::CorruptedData)?;
        let index_offset = usize::try_from(u64::from_le_bytes(index_offset.try_into().unwrap()))
            .map_err(|_| VfsError::CorruptedData)?;
        let index = data.get(index_offset..).ok_or(VfsError::CorruptedData)?;
        if index_offset < HEADER_SIZE {
            return Err(VfsError::CorruptedData);
        }

        let mut reader = Cursor::new(index);
        let count = read_u32(&mut reader)? as usize;
        if count > index.len().saturating_sub(4) / 9 {
            return Err(VfsError::CorruptedData);
        }

        let mut blocks = Vec::with_capacity(count);
        let mut start = 0usize;
        let mut packed_start = HEADER_SIZE;
        for _ in 0..count {
            let len = read_u32(&mut reader)? as usize;
            let stored_len = read_u32(&mut reader)? as usize;
            let mut codec = [0];
            reader.read_exact(&mut codec)?;
            let codec = Codec::from_byte(codec[0])?;
            if len == 0
                || len > BLOCK_SIZE
                || stored_len == 0
                || stored_len > len
                || (codec == Codec::Stored && stored_len != len)
            {
                return Err(VfsError::CorruptedData);
            }
            blocks.push(Block {
                packed_start,
                start,
                stored_len,
                len,
                codec,
            });
            start = start.checked_add(len).ok_or(VfsError::CorruptedData)?;
            packed_start = packed_start
                .checked_add(stored_len)
                .ok_or(VfsError::CorruptedData)?;
        }
        if packed_start != index_offset {
            return Err(VfsError::CorruptedData);
        }
        Ok((
            Self {
                id: NEXT_PACK_ID.fetch_add(1, Ordering::Relaxed),
                blocks,
                len: start,
            },
            &index[reader.position() as usize..],
        ))
    }

    pub(crate) fn read(&self, data: &[u8], start: usize, len: usize) -> Result<Vec<u8>, VfsError> {
        let end = start.checked_add(len).ok_or(VfsError::CorruptedData)?;
        if end > self.len {
            return Err(VfsError::CorruptedData);
        }
        if len == 0 {
            return Ok(Vec::new());
        }

        let first = self.blocks.partition_point(|block| block.start <= start) - 1;
        let block = &self.blocks[first];
        if start == block.start && len == block.len {
            return block
                .codec
                .decode(&data[block.packed_start..][..block.stored_len], len);
        }

        let mut output = Vec::with_capacity(len);
        for (index, block) in self.blocks.iter().enumerate().skip(first) {
            if block.start >= end {
                break;
            }
            let packed = &data[block.packed_start..][..block.stored_len];
            let from = start.saturating_sub(block.start);
            let through = (end - block.start).min(block.len);
            if block.codec == Codec::Stored {
                output.extend_from_slice(&packed[from..through]);
            } else if from == 0 && through == block.len {
                output.extend_from_slice(&block.codec.decode(packed, block.len)?);
            } else {
                let bytes = self.decode_shared(index, block, packed)?;
                output.extend_from_slice(&bytes[from..through]);
            }
        }
        Ok(output)
    }

    fn decode_shared(
        &self,
        index: usize,
        block: &Block,
        packed: &[u8],
    ) -> Result<Arc<Vec<u8>>, VfsError> {
        // Nearby files often share a block. Whole-block reads bypass the cache
        // so loading large level buffers does not evict the repeatedly read blocks.
        let mut cache = BLOCK_CACHE
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(position) = cache
            .iter()
            .position(|item| item.pack == self.id && item.block == index)
        {
            let item = cache.remove(position).unwrap();
            let data = Arc::clone(&item.data);
            cache.push_back(item);
            return Ok(data);
        }

        let data = Arc::new(block.codec.decode(packed, block.len)?);
        if cache.len() == CACHED_BLOCKS {
            cache.pop_front();
        }
        cache.push_back(CachedBlock {
            pack: self.id,
            block: index,
            data: Arc::clone(&data),
        });
        Ok(data)
    }
}

fn read_u32(reader: &mut impl Read) -> Result<u32, VfsError> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Packing {
    Zstd,
    Lzma2,
    Textures,
}

/// Encode a stock archive. The texture mode chooses between the stock entry and
/// a directly compressed, optionally shuffled DDS while retaining the same CRC.
pub fn write_pack<W: Write + Seek>(
    source: &MountedArchive,
    mut output: W,
    packing: Packing,
) -> Result<(), VfsError> {
    let data = source.backing.as_slice();
    if PackIndex::is_pack(data) {
        return Err(VfsError::CorruptedData);
    }
    output.write_all(MAGIC)?;
    output.write_all(&0u64.to_le_bytes())?;

    let mut writer = PackWriter {
        output,
        blocks: Vec::new(),
        len: 0,
    };
    let mut entries: Vec<_> = source.archive.entries.values().cloned().collect();
    entries.sort_unstable_by(|a, b| (a.offset, &a.name).cmp(&(b.offset, &b.name)));

    match packing {
        Packing::Textures => {
            let mut encoder = bulk::Compressor::new(3)?;
            // Multiple legacy paths can reference the same stored texture.
            let mut seen = std::collections::HashMap::new();
            for entry in &mut entries {
                let key = (
                    entry.offset,
                    entry.compressed_size,
                    entry.uncompressed_size,
                    entry.crc,
                );
                if let Some(&(offset, len)) = seen.get(&key) {
                    entry.offset = offset;
                    entry.compressed_size = len;
                    continue;
                }
                let stored = data
                    .get(entry.offset..)
                    .and_then(|rest| rest.get(..entry.compressed_size as usize))
                    .ok_or(VfsError::CorruptedData)?;
                entry.offset = writer.len;
                if entry.uncompressed_size as usize <= BLOCK_SIZE
                    && !stored.is_empty()
                    && let Ok(bytes) = source.archive.decode_entry(entry, stored)
                {
                    let shuffled = reorder_dds(&bytes, false);
                    let (input, codec) = match &shuffled {
                        Some(shuffled) => (shuffled.as_slice(), Codec::ZstdDds),
                        None => (bytes.as_slice(), Codec::Zstd),
                    };
                    let encoded = encoder.compress(input)?;
                    if encoded.len() < stored.len() {
                        writer.write_verified(codec, &encoded, &bytes)?;
                        entry.compressed_size = entry.uncompressed_size;
                        seen.insert(key, (entry.offset, entry.compressed_size));
                        continue;
                    }
                }
                for block in stored.chunks(BLOCK_SIZE) {
                    writer.write_block(Codec::Stored, block, block.len())?;
                }
                seen.insert(key, (entry.offset, entry.compressed_size));
            }
        }
        mode => {
            let mut encoder = bulk::Compressor::new(8)?;
            encoder.set_parameter(CParameter::WindowLog(24))?;
            encoder.set_parameter(CParameter::EnableLongDistanceMatching(true))?;
            for block in data.chunks(BLOCK_SIZE) {
                let (codec, encoded) = if mode == Packing::Lzma2 {
                    let mut encoder = XzEncoder::new(Vec::new(), 3);
                    encoder.write_all(block)?;
                    (Codec::Xz, encoder.finish()?)
                } else {
                    (Codec::Zstd, encoder.compress(block)?)
                };
                if encoded.len() < block.len() {
                    writer.write_verified(codec, &encoded, block)?;
                } else {
                    writer.write_block(Codec::Stored, block, block.len())?;
                }
            }
        }
    }
    writer.finish(&source.archive.header, &entries)
}

struct PackWriter<W> {
    output: W,
    blocks: Vec<(u32, u32, Codec)>,
    len: usize,
}

impl<W: Write + Seek> PackWriter<W> {
    fn write_verified(&mut self, codec: Codec, stored: &[u8], raw: &[u8]) -> Result<(), VfsError> {
        if codec.decode(stored, raw.len())? != raw {
            return Err(VfsError::CorruptedData);
        }
        self.write_block(codec, stored, raw.len())
    }

    fn write_block(&mut self, codec: Codec, stored: &[u8], len: usize) -> Result<(), VfsError> {
        self.output.write_all(stored)?;
        self.blocks.push((len as u32, stored.len() as u32, codec));
        self.len += len;
        Ok(())
    }

    fn finish(mut self, header: &ArchiveHeader, entries: &[ArchiveEntry]) -> Result<(), VfsError> {
        let index_offset = self.output.stream_position()?;
        self.output
            .write_all(&(self.blocks.len() as u32).to_le_bytes())?;
        for (len, stored_len, codec) in self.blocks {
            self.output.write_all(&len.to_le_bytes())?;
            self.output.write_all(&stored_len.to_le_bytes())?;
            self.output.write_all(&[codec as u8])?;
        }

        let metadata = format!(
            "[header]\nentry_point = \"{}\"\nauto_load = {}\n",
            header.entry_point, header.auto_load
        );
        let mut table = Vec::new();
        let prefix = header.gamedata_prefix();
        for entry in entries {
            let name = entry
                .name
                .strip_prefix(&prefix)
                .ok_or(VfsError::CorruptedData)?;
            let size = u16::try_from(16 + name.len()).map_err(|_| VfsError::CorruptedData)?;
            let offset = u32::try_from(entry.offset).map_err(|_| VfsError::CorruptedData)?;
            table.extend_from_slice(&size.to_le_bytes());
            table.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
            table.extend_from_slice(&entry.compressed_size.to_le_bytes());
            table.extend_from_slice(&entry.crc.to_le_bytes());
            table.extend_from_slice(name.as_bytes());
            table.extend_from_slice(&offset.to_le_bytes());
        }
        for (id, data) in [(666u32, metadata.as_bytes()), (1, table.as_slice())] {
            self.output.write_all(&id.to_le_bytes())?;
            self.output.write_all(&(data.len() as u32).to_le_bytes())?;
            self.output.write_all(data)?;
        }
        self.output.seek(SeekFrom::Start(8))?;
        self.output.write_all(&index_offset.to_le_bytes())?;
        self.output.flush()?;
        Ok(())
    }
}

// A byte transpose exposes repeated BC endpoints and indices to the compressor.
// Keep the DDS header and payload bytes intact after the inverse transpose.
fn reorder_dds(data: &[u8], inverse: bool) -> Option<Vec<u8>> {
    if data.len() < 128 || &data[..4] != b"DDS " {
        return None;
    }
    let (header, stride) = match &data[84..88] {
        b"DXT1" | b"ATI1" | b"BC4U" | b"BC4S" => (128, 8),
        b"DXT2" | b"DXT3" | b"DXT4" | b"DXT5" | b"ATI2" | b"BC5U" | b"BC5S" => (128, 16),
        b"DX10" if data.len() >= 148 => {
            match u32::from_le_bytes(data[128..132].try_into().unwrap()) {
                70..=72 | 79..=81 => (148, 8),
                73..=78 | 82..=84 | 94..=99 => (148, 16),
                _ => return None,
            }
        }
        _ => return None,
    };
    let payload = &data[header..];
    if !payload.len().is_multiple_of(stride) {
        return None;
    }
    let blocks = payload.len() / stride;
    let mut output = data.to_vec();
    let reordered = &mut output[header..];
    for lane in 0..stride {
        for block in 0..blocks {
            let original = block * stride + lane;
            let shuffled = lane * blocks + block;
            if inverse {
                reordered[original] = payload[shuffled];
            } else {
                reordered[shuffled] = payload[original];
            }
        }
    }
    Some(output)
}
