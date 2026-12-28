use super::{
    RAW, SPOOL,
    contracts::{Blob, BlobReader, BlobStore},
};
use anyhow::{Context, Result};
use redb::{ReadTransaction, ReadableTable, WriteTransaction};

// Both snapshot types must use the caller’s transaction, including copy/move.
macro_rules! impl_reader {
    ($tx:ty) => {
        impl BlobReader for $tx {
            fn read_blob(&self, key: Blob<'_>) -> Result<Vec<u8>> {
                let bytes = match key {
                    Blob::Message(k) => self.open_table(RAW)?.get(k)?.map(|v| v.value().to_vec()),
                    Blob::Spool(id) => self.open_table(SPOOL)?.get(id)?.map(|v| v.value().to_vec()),
                };
                bytes.context("缺少原文")
            }
        }
    };
}
impl_reader!(ReadTransaction);
impl_reader!(WriteTransaction);

impl BlobStore for WriteTransaction {
    fn put_blob(&self, key: Blob<'_>, bytes: &[u8]) -> Result<()> {
        match key {
            Blob::Message(k) => {
                self.open_table(RAW)?.insert(k, bytes)?;
            }
            Blob::Spool(id) => {
                self.open_table(SPOOL)?.insert(id, bytes)?;
            }
        }
        Ok(())
    }

    fn unlink_blob(&self, key: Blob<'_>) -> Result<()> {
        match key {
            Blob::Message(k) => {
                self.open_table(RAW)?.remove(k)?;
            }
            Blob::Spool(id) => {
                self.open_table(SPOOL)?.remove(id)?;
            }
        }
        Ok(())
    }
}
