//! Simulated standard and OpenSSH argument-order servers for link probing.
use super::links::{create, probe};
use russh_sftp::{
    client::{Config, RawSftpSession},
    protocol::{Attrs, File, FileAttributes, Name, SftpString, Status, StatusCode},
    server::Handler,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
struct Fake {
    links: Arc<Mutex<HashMap<String, String>>>,
    directories: Arc<Mutex<Vec<String>>>,
    reversed: bool,
    ambiguous: bool,
}
fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}
impl Handler for Fake {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }
    async fn mkdir(
        &mut self,
        id: u32,
        path: SftpString,
        _: FileAttributes,
    ) -> Result<Status, StatusCode> {
        self.directories
            .lock()
            .unwrap()
            .push(path.into_string().unwrap());
        Ok(ok(id))
    }
    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        let path = path.into_string().unwrap();
        self.directories.lock().unwrap().retain(|p| p != &path);
        Ok(ok(id))
    }
    async fn symlink(
        &mut self,
        id: u32,
        linkpath: SftpString,
        targetpath: SftpString,
    ) -> Result<Status, StatusCode> {
        let linkpath = linkpath.into_string().unwrap();
        let targetpath = targetpath.into_string().unwrap();
        let (link, target) = if self.reversed {
            (targetpath, linkpath)
        } else {
            (linkpath, targetpath)
        };
        let mut links = self.links.lock().unwrap();
        if links.contains_key(&link) {
            return Err(StatusCode::Failure);
        }
        if self.ambiguous {
            links.insert(target.clone(), link.clone());
        }
        links.insert(link, target);
        Ok(ok(id))
    }
    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let path = path.into_string().unwrap();
        if !self.links.lock().unwrap().contains_key(&path) {
            return Err(StatusCode::NoSuchFile);
        }
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(0o120777);
        Ok(Attrs { id, attrs })
    }
    async fn readlink(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let path = path.into_string().unwrap();
        let links = self.links.lock().unwrap();
        let target = links.get(&path).ok_or(StatusCode::NoSuchFile)?;
        Ok(Name {
            id,
            files: vec![File::dummy(target.clone())],
        })
    }
    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, StatusCode> {
        let path = path.into_string().unwrap();
        if self.links.lock().unwrap().remove(&path).is_none() {
            return Err(StatusCode::NoSuchFile);
        }
        Ok(ok(id))
    }
}

#[tokio::test]
async fn probe_and_create_work_for_both_sftp_dialects_without_touching_target() {
    for reversed in [false, true] {
        let server = Fake {
            links: Arc::default(),
            directories: Arc::default(),
            reversed,
            ambiguous: false,
        };
        let state = server.clone();
        let (local, remote) = tokio::io::duplex(65536);
        russh_sftp::server::run(remote, server).await;
        let client = RawSftpSession::new_with_config(local, Config::default());
        client.init().await.unwrap();
        let order = probe(&client, "/destination").await.unwrap();
        assert!(state.directories.lock().unwrap().is_empty());
        assert!(state.links.lock().unwrap().is_empty());
        create(&client, order, "/destination/link", "../outside")
            .await
            .unwrap();
        let links = state.links.lock().unwrap();
        assert_eq!(links.get("/destination/link").unwrap(), "../outside");
        assert!(!links.contains_key("../outside"));
    }
}

#[tokio::test]
async fn ambiguous_server_fails_closed_and_reports_isolated_probe_directory() {
    let server = Fake {
        links: Arc::default(),
        directories: Arc::default(),
        reversed: false,
        ambiguous: true,
    };
    let state = server.clone();
    let (local, remote) = tokio::io::duplex(65536);
    russh_sftp::server::run(remote, server).await;
    let client = RawSftpSession::new_with_config(local, Config::default());
    client.init().await.unwrap();
    let error = match probe(&client, "/destination").await {
        Ok(_) => panic!("ambiguous server was accepted"),
        Err(e) => e.to_string(),
    };
    let dirs = state.directories.lock().unwrap();
    assert_eq!(dirs.len(), 1);
    assert!(error.contains(&dirs[0]));
    assert!(dirs[0].starts_with("/destination/.metroterm-link-probe-"));
    let links = state.links.lock().unwrap();
    assert_eq!(links.len(), 2);
    assert!(
        links
            .keys()
            .all(|p| p.starts_with(&format!("{}/", dirs[0])))
    );
}
