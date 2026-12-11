//! Découverte mDNS des appareils listeningUnicorns.

use crate::persistence::cast_store::DeviceIdentity;
use domain::entities::cast::{CastDevice, CAST_PROTO};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Type de service mDNS. Limité à 15 octets (RFC 6763) : `_listeningunicorns` en fait 18
/// et mdns-sd refuse alors de l'annoncer, en silence.
pub const SERVICE_TYPE: &str = "_lunicorns._tcp.local.";

/// Construit un appareil à partir des propriétés TXT ; `None` sans `id` ni `name`.
pub fn device_from_txt(host: &str, port: u16, txt: &HashMap<String, String>) -> Option<CastDevice> {
    let id = txt.get("id").filter(|s| !s.is_empty())?;
    let name = txt.get("name").filter(|s| !s.is_empty())?;
    let proto = txt.get("proto").and_then(|p| p.parse().ok()).unwrap_or(0);
    Some(CastDevice {
        id: id.clone(),
        name: name.clone(),
        host: host.to_string(),
        port,
        proto,
    })
}

/// Annonce cet appareil et liste les autres en continu.
pub struct Discovery {
    daemon: ServiceDaemon,
    devices: Arc<Mutex<HashMap<String, CastDevice>>>,
    thread: Option<JoinHandle<()>>,
}

impl Discovery {
    pub fn start(me: &DeviceIdentity, port: u16) -> Result<Discovery, String> {
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        let txt: HashMap<String, String> = [
            ("id", me.id.clone()),
            ("name", me.name.clone()),
            ("proto", CAST_PROTO.to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let instance = format!("listeningUnicorns-{}", me.id);
        let info = ServiceInfo::new(
            SERVICE_TYPE,
            &instance,
            &format!("{instance}.local."),
            "",
            port,
            txt,
        )
        .map_err(|e| e.to_string())?
        .enable_addr_auto();
        daemon.register(info).map_err(|e| e.to_string())?;
        let rx = daemon.browse(SERVICE_TYPE).map_err(|e| e.to_string())?;

        let devices: Arc<Mutex<HashMap<String, CastDevice>>> = Default::default();
        let map = devices.clone();
        let my_id = me.id.clone();
        let thread = std::thread::spawn(move || {
            // fullname -> id, pour retirer l'appareil quand le service disparaît.
            let mut names: HashMap<String, String> = HashMap::new();
            while let Ok(event) = rx.recv() {
                match event {
                    ServiceEvent::ServiceResolved(svc) => {
                        let addr = svc
                            .get_addresses_v4()
                            .into_iter()
                            .next()
                            .map(|a| a.to_string())
                            .or_else(|| {
                                svc.get_addresses()
                                    .iter()
                                    .next()
                                    .map(|a| a.to_ip_addr().to_string())
                            });
                        let Some(host) = addr else { continue };
                        let props: HashMap<String, String> = svc
                            .get_properties()
                            .iter()
                            .map(|p| (p.key().to_string(), p.val_str().to_string()))
                            .collect();
                        if let Some(dev) = device_from_txt(&host, svc.get_port(), &props) {
                            if dev.id != my_id {
                                names.insert(svc.get_fullname().to_string(), dev.id.clone());
                                map.lock().unwrap().insert(dev.id.clone(), dev);
                            }
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        if let Some(id) = names.remove(&fullname) {
                            map.lock().unwrap().remove(&id);
                        }
                    }
                    _ => {}
                }
            }
        });
        Ok(Discovery {
            daemon,
            devices,
            thread: Some(thread),
        })
    }

    /// Appareils vus, sans soi-même, triés par nom.
    pub fn devices(&self) -> Vec<CastDevice> {
        let mut v: Vec<CastDevice> = self.devices.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        v
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let _ = self.daemon.shutdown();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn txt(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn txt_without_id_is_ignored() {
        assert!(device_from_txt("h", 1, &txt(&[("name", "n"), ("proto", "1")])).is_none());
        assert!(device_from_txt("h", 1, &txt(&[("id", "i"), ("proto", "1")])).is_none());
    }

    #[test]
    fn missing_proto_is_zero() {
        let d = device_from_txt("10.0.0.2", 99, &txt(&[("id", "i"), ("name", "Salon")])).unwrap();
        assert_eq!(d.proto, 0);
        assert_eq!(
            (d.host.as_str(), d.port, d.name.as_str()),
            ("10.0.0.2", 99, "Salon")
        );
    }

    #[test]
    #[ignore = "demande le multicast local : à lancer à la main"]
    fn discovery_sees_another_instance_on_loopback() {
        let a = DeviceIdentity {
            id: "aaa".into(),
            name: "Alpha".into(),
        };
        let b = DeviceIdentity {
            id: "bbb".into(),
            name: "Beta".into(),
        };
        let da = Discovery::start(&a, 4001).unwrap();
        let db = Discovery::start(&b, 4002).unwrap();
        let mut seen = false;
        for _ in 0..40 {
            let list = da.devices();
            assert!(list.iter().all(|d| d.id != "aaa"));
            if list
                .iter()
                .any(|d| d.id == "bbb" && d.port == 4002 && d.proto == 1)
            {
                seen = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        da.stop();
        db.stop();
        assert!(seen);
    }
}
