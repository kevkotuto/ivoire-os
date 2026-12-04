//! Network settings for the two-column native preferences window.
use super::super::{Canvas, Font, INK, MUTED, Rect, WHITE};
use crate::desktop_ipv6 as ipv6;
use crate::desktop_network::{self, Config, Snapshot};
use alloc::{
    format,
    string::{String, ToString},
};
use core::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4};

type Label = (&'static str, &'static str);
fn tr(label: Label, en: bool) -> &'static str {
    if en { label.1 } else { label.0 }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Topic {
    Wan,
    Ethernet,
    Wifi24,
    Wifi5,
    Ip,
    Ip6,
    Dns,
    Proxy,
    Vpn,
    Priority,
    Bond,
    Bridge,
    Share,
}
use Topic::*;
const GROUPS: [Label; 3] = [
    ("Interfaces", "Interfaces"),
    ("Configuration", "Configuration"),
    ("Avancé", "Advanced"),
];
const TOPICS: [&[Topic]; 3] = [
    &[Wan, Ethernet, Wifi24, Wifi5],
    &[Ip, Ip6, Dns, Proxy, Vpn],
    &[Priority, Bond, Bridge, Share],
];
impl Topic {
    fn label(self) -> Label {
        match self {
            Wan => ("Route WAN", "WAN route"),
            Ethernet => ("Ethernet", "Ethernet"),
            Wifi24 => ("WLAN 2,4 GHz", "WLAN 2.4 GHz"),
            Wifi5 => ("WLAN 5 GHz", "WLAN 5 GHz"),
            Ip => ("Adresse IPv4", "IPv4 address"),
            Ip6 => ("Adresse IPv6", "IPv6 address"),
            Dns => ("Serveur DNS", "DNS server"),
            Proxy => ("Proxy HTTP", "HTTP proxy"),
            Vpn => ("VPN", "VPN"),
            Priority => ("Priorité des interfaces", "Interface priority"),
            Bond => ("Agrégation", "Link aggregation"),
            Bridge => ("Pont réseau", "Network bridge"),
            Share => ("Partage de connexion", "Connection sharing"),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Editor {
    Dns,
    Static,
    Static6,
    Proxy,
}
const INACTIVE: Label = ("Inactif", "Inactive");
const BACK: Rect = Rect::new(607, 128, 81, 32);
fn tab(i: usize) -> Rect {
    Rect::new(298 + i * 135, 183, 130, 30)
}
fn row(i: usize) -> Rect {
    Rect::new(298, 220 + i * 38, 402, 34)
}
fn field(i: usize) -> Rect {
    Rect::new(417, 221 + i * 39, 282, 33)
}
fn button(i: usize) -> Rect {
    Rect::new(298 + i * 204, 342, 196, 32)
}

pub(super) struct Network {
    group: usize,
    topic: Option<Topic>,
    selected: usize,
    interface: usize,
    state: Option<Snapshot>,
    v6: Option<ipv6::Snapshot>,
    count: usize,
    active: Option<usize>,
    preferred: Option<usize>,
    proxy: Option<SocketAddrV4>,
    carrier: Option<bool>,
    key_action: Option<usize>,
    sampled_second: Option<u64>,
    editor: Option<Editor>,
    fields: [String; 3],
    focus: usize,
    replace: bool,
    notice: Option<Label>,
}
impl Network {
    pub fn new() -> Self {
        Self {
            group: 0,
            topic: None,
            selected: 0,
            interface: 0,
            state: None,
            v6: None,
            count: 0,
            active: None,
            preferred: None,
            proxy: None,
            carrier: None,
            key_action: None,
            sampled_second: None,
            editor: None,
            fields: core::array::from_fn(|_| String::new()),
            focus: 0,
            replace: false,
            notice: None,
        }
    }
    pub fn sample(&mut self) -> bool {
        let second = crate::desktop_view::performance::now_millis() / 1000;
        if self.sampled_second == Some(second) {
            return false;
        }
        self.sampled_second = Some(second);
        self.refresh()
    }
    fn online(&self) -> bool {
        self.state.is_some_and(|s| s.mac.is_some())
    }
    fn refresh(&mut self) -> bool {
        let state = desktop_network::snapshot();
        let v6 = if self.topic == Some(Ip6) {
            Some(ipv6::snapshot())
        } else {
            None
        };
        let count = crate::net::interface_count();
        let active = crate::net::active_index();
        let preferred = crate::net::preferred_index();
        let carrier = if state.mac.is_some() && self.topic == Some(Priority) {
            crate::net::interface_link(self.interface)
        } else {
            None
        };
        let proxy = if self.topic == Some(Proxy) {
            crate::http_proxy::current()
        } else {
            self.proxy
        };
        let changed = self.v6 != v6
            || self.state != Some(state)
            || self.count != count
            || self.active != active
            || self.preferred != preferred
            || self.carrier != carrier
            || self.proxy != proxy;
        self.state = Some(state);
        self.v6 = v6;
        self.count = count;
        self.active = active;
        self.preferred = preferred;
        self.proxy = proxy;
        self.carrier = carrier;
        self.interface = self.interface.min(count.saturating_sub(1));
        changed
    }
    pub fn enter_section(&mut self) {
        self.topic = None;
        self.editor = None;
        self.notice = None;
        self.refresh();
    }
    fn select(&mut self, i: usize) {
        self.key_action = None;
        self.selected = i;
        self.topic = Some(TOPICS[self.group][i]);
        self.notice = None;
        self.interface = self.active.unwrap_or(0);
        self.refresh();
    }
    fn group(&mut self, n: usize) {
        self.group = n;
        self.key_action = None;
        self.selected = 0;
        self.topic = None;
        self.notice = None;
        self.editor = None;
    }
    pub fn back(&mut self) -> bool {
        if self.editor.take().is_none() && self.topic.take().is_none() {
            return false;
        }
        self.notice = None;
        true
    }
    fn field_count(&self) -> usize {
        match self.editor {
            Some(Editor::Static) => 3,
            Some(Editor::Static6) => 2,
            Some(_) => 1,
            None => 0,
        }
    }
    pub fn text_target(&self, x: i32, y: i32) -> bool {
        (0..self.field_count()).any(|i| field(i).contains(x, y))
    }
    fn edit(&mut self, mode: Editor) {
        let Some(s) = self.state else { return };
        self.fields = match mode {
            Editor::Static6 => {
                let Some(v6) = self.v6 else { return };
                let (address, prefix, gateway) = match v6.config {
                    ipv6::Config::Static {
                        address,
                        prefix,
                        gateway,
                    } => (Some(address), prefix, gateway),
                    ipv6::Config::Auto => (v6.address, v6.prefix, v6.gateway),
                };
                [
                    address
                        .map_or_else(String::new, |a| format!("{}/{}", Ipv6Addr::from(a), prefix)),
                    gateway.map_or_else(String::new, |a| Ipv6Addr::from(a).to_string()),
                    String::new(),
                ]
            }
            Editor::Dns => [
                ip(match s.config {
                    Config::Dhcp => s.dhcp_dns,
                    Config::Static { dns, .. } => dns,
                }),
                String::new(),
                String::new(),
            ],
            Editor::Proxy => [
                self.proxy.map_or_else(String::new, |a| a.to_string()),
                String::new(),
                String::new(),
            ],
            Editor::Static => {
                let (a, p, g, d) = match s.config {
                    Config::Static {
                        address,
                        prefix,
                        gateway,
                        dns,
                    } => (Some(address), prefix, gateway, dns),
                    Config::Dhcp => (s.address, s.prefix, s.gateway, s.dns),
                };
                [
                    a.map_or_else(String::new, |a| format!("{}/{}", Ipv4Addr::from(a), p)),
                    ip(g),
                    ip(d),
                ]
            }
        };
        self.editor = Some(mode);
        self.focus = 0;
        self.replace = true;
        self.notice = None;
    }
    pub fn type_char(&mut self, ch: char) -> bool {
        if self.editor.is_none() {
            return false;
        }
        let is_v6 = self.editor == Some(Editor::Static6);
        if ch.is_ascii_digit() || matches!(ch, '.' | '/' | ':') || (is_v6 && ch.is_ascii_hexdigit())
        {
            if self.replace {
                self.fields[self.focus].clear();
                self.replace = false;
            }
            if self.fields[self.focus].len() < if is_v6 { 49 } else { 24 } {
                self.fields[self.focus].push(ch);
            }
            self.notice = None;
        }
        true
    }
    pub fn erase(&mut self) -> bool {
        if self.editor.is_none() {
            return false;
        }
        if self.replace {
            self.fields[self.focus].clear();
            self.replace = false;
        } else {
            self.fields[self.focus].pop();
        }
        self.notice = None;
        true
    }
    fn save(&mut self) {
        let ok = match self.editor {
            Some(Editor::Static6) => {
                let result = static_ipv6(&self.fields)
                    .ok_or("format")
                    .and_then(ipv6::apply);
                if let Err(reason) = result {
                    self.notice = Some(match reason {
                        "format" => (
                            "Adresse ou préfixe illisible.",
                            "Invalid address or prefix.",
                        ),
                        "storage" => (
                            "Écriture sur disque impossible.",
                            "Unable to write to disk.",
                        ),
                        "offline" => ("Interface indisponible.", "Interface unavailable."),
                        _ => (
                            "Adresse ou passerelle incompatible.",
                            "Incompatible address or gateway.",
                        ),
                    });
                    return;
                }
                true
            }
            Some(Editor::Dns) => {
                let text = &self.fields[0];
                let dns = if text.is_empty() {
                    Some(None)
                } else {
                    text.parse::<Ipv4Addr>().ok().map(|a| Some(a.octets()))
                };
                dns.is_some_and(|dns| match self.state.map(|s| s.config) {
                    Some(Config::Dhcp) => desktop_network::set_dhcp_dns(dns).is_ok(),
                    Some(Config::Static {
                        address,
                        prefix,
                        gateway,
                        ..
                    }) => desktop_network::apply(Config::Static {
                        address,
                        prefix,
                        gateway,
                        dns,
                    })
                    .is_ok(),
                    None => false,
                })
            }
            Some(Editor::Proxy) => crate::http_proxy::set(&self.fields[0]).is_ok(),
            Some(Editor::Static) => static_config(&self.fields)
                .is_some_and(|config| desktop_network::apply(config).is_ok()),
            None => return,
        };
        self.notice = Some(if ok {
            ("Enregistré", "Saved")
        } else {
            (
                "Vérifiez les valeurs et le stockage.",
                "Check the values and storage.",
            )
        });
        if ok {
            self.editor = None;
            self.refresh();
        }
    }
    pub fn enter(&mut self) -> bool {
        if self.editor.is_some() {
            self.save()
        } else if self.topic.is_none() {
            self.select(self.selected)
        } else if let Some(i) = self.key_action {
            let r = button(i);
            self.click(r.x as i32 + 3, r.y as i32 + 3)
        } else {
            return false;
        }
        true
    }
    fn action_count(&self) -> usize {
        match self.topic {
            Some(Ip) if self.online() => 2,
            Some(Ip6) if self.v6.is_some_and(|s| s.link_local.is_some()) => 2,
            Some(Dns) if self.online() => 1,
            Some(Proxy) => 1 + usize::from(self.proxy.is_some()),
            Some(Priority) if self.online() && self.count > 1 => {
                1 + usize::from(self.preferred != Some(self.interface))
            }
            _ => 0,
        }
    }
    pub fn navigate(&mut self, key: u8, reverse: bool) -> bool {
        let fields = self.field_count();
        if fields > 1 && matches!(key, 0x2b | 0x51 | 0x52) {
            self.focus = (self.focus
                + if key == 0x52 || reverse {
                    fields - 1
                } else {
                    1
                })
                % fields;
            self.replace = true;
            return true;
        }
        if self.editor.is_none() && self.topic.is_some() && self.action_count() > 0 {
            let n = self.action_count();
            self.key_action = Some(self.key_action.map_or(0, |i| (i + 1) % n));
            return true;
        }
        if self.editor.is_none() && self.topic.is_none() {
            match key {
                0x4f | 0x50 => self.group((self.group + if key == 0x4f { 1 } else { 2 }) % 3),
                0x51 | 0x52 | 0x2b => {
                    let count = TOPICS[self.group].len();
                    self.selected =
                        (self.selected + if key == 0x52 || reverse { count - 1 } else { 1 }) % count
                }
                _ => return false,
            }
            return true;
        }
        false
    }
    pub fn click(&mut self, x: i32, y: i32) {
        if self.topic.is_some() && BACK.contains(x, y) {
            self.back();
            return;
        }
        if let Some(i) = (0..3).find(|&i| tab(i).contains(x, y)) {
            self.group(i);
            return;
        }
        if self.editor.is_some() {
            let n = self.field_count();
            if let Some(i) = (0..n).find(|&i| field(i).contains(x, y)) {
                self.focus = i;
                self.replace = true;
            }
            if button(0).contains(x, y) {
                self.save();
            }
            if button(1).contains(x, y) {
                self.back();
            }
            return;
        }
        let Some(topic) = self.topic else {
            if let Some(i) = (0..TOPICS[self.group].len()).find(|&i| row(i).contains(x, y)) {
                self.select(i);
            }
            return;
        };
        let left = button(0).contains(x, y);
        let right = button(1).contains(x, y);
        match topic {
            Ip if left && self.online() => {
                self.notice = Some(if desktop_network::apply(Config::Dhcp).is_ok() {
                    ("DHCP demandé", "DHCP requested")
                } else {
                    ("Échec de configuration", "Configuration failed")
                });
                self.refresh();
            }
            Ip if right && self.online() => self.edit(Editor::Static),
            Ip6 if self.action_count() > 0 && left => {
                self.notice = Some(if ipv6::apply(ipv6::Config::Auto).is_ok() {
                    ("Configuration automatique", "Automatic configuration")
                } else {
                    ("Échec de configuration", "Configuration failed")
                });
                self.refresh();
            }
            Ip6 if self.action_count() > 0 && right => self.edit(Editor::Static6),
            Dns if left && self.online() => self.edit(Editor::Dns),
            Proxy if left => self.edit(Editor::Proxy),
            Proxy if right && self.proxy.is_some() => {
                self.notice = Some(if crate::http_proxy::set("").is_ok() {
                    ("Accès direct", "Direct access")
                } else {
                    ("Échec de sauvegarde", "Save failed")
                });
                self.refresh();
            }
            Priority if left && self.online() && self.count > 1 => {
                self.interface = (self.interface + 1) % self.count;
                self.refresh();
                self.notice = None;
            }
            Priority
                if right
                    && self.online()
                    && self.count > 1
                    && self.preferred != Some(self.interface) =>
            {
                self.notice = Some(if crate::net::select_interface(self.interface) {
                    ("Interface sélectionnée", "Interface selected")
                } else {
                    ("Changement impossible", "Switch failed")
                });
                self.refresh();
            }
            _ => {}
        }
    }
    pub fn title(&self, en: bool) -> &'static str {
        self.topic
            .map_or(tr(("Réseau", "Network"), en), |t| tr(t.label(), en))
    }
}
fn ip(a: Option<[u8; 4]>) -> String {
    a.map_or_else(String::new, |v| Ipv4Addr::from(v).to_string())
}
fn static_ipv6(fields: &[String; 3]) -> Option<ipv6::Config> {
    let (address, prefix) = fields[0].split_once('/')?;
    let gateway = if fields[1].is_empty() {
        None
    } else {
        Some(fields[1].parse::<Ipv6Addr>().ok()?.octets())
    };
    Some(ipv6::Config::Static {
        address: address.parse::<Ipv6Addr>().ok()?.octets(),
        prefix: prefix.parse().ok()?,
        gateway,
    })
}
fn static_config(fields: &[String; 3]) -> Option<Config> {
    let (address, prefix) = fields[0].split_once('/')?;
    let optional = |s: &str| {
        if s.is_empty() {
            Some(None)
        } else {
            s.parse::<Ipv4Addr>().ok().map(|x| Some(x.octets()))
        }
    };
    Some(Config::Static {
        address: address.parse::<Ipv4Addr>().ok()?.octets(),
        prefix: prefix.parse().ok()?,
        gateway: optional(&fields[1])?,
        dns: optional(&fields[2])?,
    })
}

impl Canvas {
    fn network_rect(&self, r: Rect) -> Rect {
        if self.clip.x != 298 * self.scale {
            return r;
        }
        let width = self.clip.w / self.scale;
        let left = (r.x - 298) * width / 402;
        let right = (r.x + r.w - 298) * width / 402;
        Rect::new(298 + left, r.y, right - left, r.h)
    }
    fn network_button(&self, r: Rect, label: &str, primary: bool) {
        let r = self.network_rect(r);
        self.dock_shape(
            r,
            8,
            if primary { 0x514b89 } else { 0xeeeaf6 },
            if primary { 0x514b89 } else { 0xd0cadd },
        );
        self.centered(
            r.x + r.w / 2,
            r.y + 21,
            label,
            Font::Caption,
            if primary { WHITE } else { INK },
        );
    }
    fn network_row(&self, i: usize, label: &str, value: &str, focus: bool) {
        let r = self.network_rect(row(i));
        self.dock_shape(
            r,
            8,
            if focus { 0xe3def3 } else { 0xf0edf5 },
            if focus { 0xa59bc7 } else { 0xe3dfeb },
        );
        self.text(
            r.x + 12,
            r.y + 22,
            label.chars(),
            Font::Caption,
            r.x + 242,
            INK,
        );
        let px = value
            .chars()
            .map(|ch| Font::Caption.atlas(self.scale).glyph(ch).advance)
            .sum::<usize>()
            .div_ceil(self.scale);
        self.text(
            (r.x + r.w - 12).saturating_sub(px).max(r.x + 125),
            r.y + 22,
            value.chars(),
            Font::Caption,
            r.x + r.w - 7,
            MUTED,
        );
    }
    pub(super) fn network(&self, n: &Network, en: bool) {
        let l = |fr, en_text| tr((fr, en_text), en);
        for (i, label) in GROUPS.into_iter().enumerate() {
            self.network_button(tab(i), tr(label, en), n.group == i);
        }
        let Some(s) = n.state else { return };
        if n.topic.is_some() {
            self.network_button(BACK, l("Retour", "Back"), false);
        }
        if let Some(editor) = n.editor {
            let labels = if editor == Editor::Static {
                &[
                    ("IPv4 / préfixe", "IPv4 / prefix"),
                    ("Passerelle", "Gateway"),
                    ("DNS", "DNS"),
                ][..]
            } else if editor == Editor::Static6 {
                &[
                    ("IPv6 / préfixe", "IPv6 / prefix"),
                    ("Passerelle", "Gateway"),
                ][..]
            } else if editor == Editor::Dns {
                &[("Serveur IPv4", "IPv4 server")][..]
            } else {
                &[("IPv4:port", "IPv4:port")][..]
            };
            for (i, label) in labels.iter().enumerate() {
                let r = self.network_rect(field(i));
                self.label(303, r.y + 21, tr(*label, en), Font::Caption, INK);
                self.dock_shape(r, 7, WHITE, if i == n.focus { 0x514b89 } else { 0xd1ccdc });
                let value = &n.fields[i];
                let x = r.x + 10;
                let visible = super::super::VisibleText::tail(value, r.w - 20, self);
                let end = self.text(
                    x,
                    r.y + 21,
                    visible.chars(),
                    Font::Caption,
                    r.x + r.w - 8,
                    INK,
                );
                if i == n.focus {
                    if n.replace && !value.is_empty() {
                        self.fill(Rect::new(x, r.y + 24, end.saturating_sub(x), 1), 0x514b89);
                    } else {
                        self.fill(Rect::new(end + 1, r.y + 8, 1, 17), 0x514b89);
                    }
                }
            }
            if editor == Editor::Dns && matches!(s.config, Config::Dhcp) {
                self.label(
                    304,
                    287,
                    l(
                        "Laissez vide pour utiliser le DNS du bail DHCP.",
                        "Leave empty to use the DNS from the DHCP lease.",
                    ),
                    Font::Caption,
                    MUTED,
                );
            }
            self.network_button(button(0), l("Enregistrer", "Save"), true);
            self.network_button(button(1), l("Annuler", "Cancel"), false);
        } else if let Some(topic) = n.topic {
            let route = n
                .active
                .map_or_else(|| l("Aucune", "None").to_string(), |i| format!("eth{i}"));
            let show_ip = |addr| {
                let v = ip(addr);
                if v.is_empty() { String::from("—") } else { v }
            };
            let mode = if matches!(s.config, Config::Dhcp) {
                "DHCP"
            } else {
                l("Statique", "Static")
            };
            let pending =
                s.mac.is_some() && matches!(s.config, Config::Dhcp) && s.address.is_none();
            let unavailable = tr(INACTIVE, en);
            let status = match topic {
                Wan => [
                    (l("Interface en usage", "Active interface"), route.clone()),
                    (l("Passerelle IPv4", "IPv4 gateway"), show_ip(s.gateway)),
                    (
                        l("Accès Internet", "Internet access"),
                        l("Non vérifié", "Not verified").into(),
                    ),
                ],
                Ethernet => [
                    (
                        l("Cartes détectées", "Detected adapters"),
                        n.count.to_string(),
                    ),
                    (l("Interface en usage", "Active interface"), route.clone()),
                    (
                        l("Adresse MAC", "MAC address"),
                        s.mac.map_or_else(
                            || "—".into(),
                            |a| {
                                format!(
                                    "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                                    a[0], a[1], a[2], a[3], a[4], a[5]
                                )
                            },
                        ),
                    ),
                ],
                Wifi24 | Wifi5 => [
                    (
                        l("Bande", "Band"),
                        if topic == Wifi24 {
                            l("2,4 GHz", "2.4 GHz")
                        } else {
                            "5 GHz"
                        }
                        .into(),
                    ),
                    (
                        l("Pilote radio", "Radio driver"),
                        l("Indisponible", "Unavailable").into(),
                    ),
                    (
                        l("Réseau associé", "Associated network"),
                        l("Aucun", "None").into(),
                    ),
                ],
                Ip => [
                    (l("Méthode", "Method"), mode.into()),
                    (
                        l("Adresse / préfixe", "Address / prefix"),
                        s.address.map_or_else(
                            || {
                                if pending {
                                    l("Bail en attente", "Awaiting lease").into()
                                } else {
                                    "—".into()
                                }
                            },
                            |a| format!("{}/{}", Ipv4Addr::from(a), s.prefix),
                        ),
                    ),
                    (l("Passerelle", "Gateway"), show_ip(s.gateway)),
                ],
                Ip6 => {
                    let Some(v) = n.v6 else { return };
                    let auto = matches!(v.config, ipv6::Config::Auto);
                    let addr = |a: Option<[u8; 16]>| {
                        a.map_or_else(|| "—".into(), |a| Ipv6Addr::from(a).to_string())
                    };
                    let pending = match v.config {
                        ipv6::Config::Static {
                            address,
                            prefix,
                            gateway,
                        } if v.address.is_none() => Some((address, prefix, gateway)),
                        _ => None,
                    };
                    [
                        (
                            if pending.is_some() {
                                l(
                                    "Adresse statique configurée · inactive",
                                    "Configured static address · inactive",
                                )
                            } else if auto {
                                l("Adresse · automatique", "Address · automatic")
                            } else {
                                l("Adresse · statique", "Address · static")
                            },
                            v.address.map_or_else(
                                || {
                                    if let Some((address, prefix, _)) = pending {
                                        return format!("{}/{}", Ipv6Addr::from(address), prefix);
                                    }
                                    if auto && v.link_local.is_some() {
                                        l("En attente d’annonce", "Awaiting advertisement")
                                    } else {
                                        "—"
                                    }
                                    .into()
                                },
                                |a| format!("{}/{}", Ipv6Addr::from(a), v.prefix),
                            ),
                        ),
                        (
                            l("Locale au lien", "Link-local address"),
                            addr(v.link_local),
                        ),
                        (
                            if pending.is_some() {
                                l("Passerelle configurée", "Configured gateway")
                            } else {
                                l("Passerelle", "Gateway")
                            },
                            addr(v.gateway.or(pending.and_then(|(_, _, g)| g))),
                        ),
                    ]
                }
                Dns => [
                    (l("Serveur IPv4", "IPv4 server"), show_ip(s.dns)),
                    (
                        l("Source", "Source"),
                        if matches!(s.config, Config::Dhcp) && s.dhcp_dns.is_some() {
                            l("Manuelle", "Manual")
                        } else {
                            mode
                        }
                        .into(),
                    ),
                    (
                        l("Résolveur", "Resolver"),
                        if s.dns.is_some() {
                            l("Configuré", "Configured")
                        } else {
                            l("Aucun serveur", "No server")
                        }
                        .into(),
                    ),
                ],
                Proxy => [
                    (l("Protocole", "Protocol"), "HTTP".into()),
                    (
                        l("Mode applicatif", "Application mode"),
                        if n.proxy.is_some() {
                            l("Manuel", "Manual")
                        } else {
                            l("Direct", "Direct")
                        }
                        .into(),
                    ),
                    (
                        l("Adresse et port", "Address and port"),
                        n.proxy.map_or_else(|| "—".into(), |a| a.to_string()),
                    ),
                ],
                Priority => [
                    (l("Interface en usage", "Active interface"), route),
                    (
                        l("Prioritaire", "Preferred"),
                        n.preferred
                            .map_or_else(|| "—".into(), |i| format!("eth{i}")),
                    ),
                    (
                        l("Interface choisie", "Selected interface"),
                        if n.count == 0 {
                            "—".into()
                        } else {
                            format!(
                                "eth{} · {}",
                                n.interface,
                                match n.carrier {
                                    Some(true) => l("porteuse", "carrier"),
                                    Some(false) => l("sans porteuse", "no carrier"),
                                    None => l("inconnue", "unknown"),
                                }
                            )
                        },
                    ),
                ],
                Bond => [
                    (
                        l("Connexions TCP", "TCP connections"),
                        l("Multiples par interface", "Multiple per interface").into(),
                    ),
                    (
                        l("Agrégation des liens", "Link aggregation"),
                        l("Non prise en charge", "Unsupported").into(),
                    ),
                    (
                        l("Groupe de liens", "Bond group"),
                        l("Aucun", "None").into(),
                    ),
                ],
                Vpn | Bridge | Share => [
                    (
                        l("Service", "Service"),
                        match topic {
                            Vpn => l("Tunnel VPN", "VPN tunnel"),
                            Bridge => l("Pont Ethernet", "Ethernet bridge"),
                            _ => l("Routage / NAT", "Routing / NAT"),
                        }
                        .into(),
                    ),
                    (
                        l("Prise en charge", "Support"),
                        l("Indisponible", "Unavailable").into(),
                    ),
                    (l("État", "Status"), unavailable.into()),
                ],
            };
            for (i, (title, value)) in status.iter().enumerate() {
                if topic == Ip6 {
                    let r = self.network_rect(row(i));
                    self.dock_shape(r, 7, 0xf0edf5, 0xe3dfeb);
                    self.label(r.x + 9, r.y + 14, title, Font::Caption, MUTED);
                    self.text(
                        r.x + 9,
                        r.y + 30,
                        value.chars(),
                        Font::Caption,
                        r.x + r.w - 5,
                        INK,
                    );
                } else {
                    self.network_row(i, title, value, false);
                }
            }
            match topic {
                Ip if n.online() => {
                    self.network_button(button(0), "DHCP", false);
                    self.network_button(button(1), l("Adresse statique", "Static address"), false);
                }
                Ip6 if n.action_count() > 0 => {
                    self.network_button(button(0), l("Automatique", "Automatic"), false);
                    self.network_button(button(1), l("Adresse statique", "Static address"), false);
                }
                Dns if n.online() => {
                    self.network_button(button(0), l("Configurer le DNS", "Configure DNS"), false)
                }
                Proxy => {
                    self.network_button(button(0), l("Configurer", "Configure"), false);
                    if n.proxy.is_some() {
                        self.network_button(
                            button(1),
                            l("Accès direct", "Use direct access"),
                            false,
                        );
                    }
                }
                Priority if n.online() && n.count > 1 => {
                    self.network_button(button(0), l("Carte suivante", "Next adapter"), false);
                    if n.preferred != Some(n.interface) {
                        self.network_button(
                            button(1),
                            l("Rendre prioritaire", "Make preferred"),
                            true,
                        );
                    }
                }
                _ => {}
            }
        } else {
            for (i, topic) in TOPICS[n.group].iter().enumerate() {
                self.network_row(i, tr(topic.label(), en), "›", n.selected == i);
            }
        }
        if n.editor.is_none()
            && let Some(i) = n.key_action
            && i < n.action_count()
        {
            let r = self.network_rect(button(i));
            self.fill(Rect::new(r.x + 20, r.y + r.h - 4, r.w - 40, 2), 0x8178ac);
        }
        if let Some(msg) = n.notice {
            self.text(304, 397, tr(msg, en).chars(), Font::Caption, 700, MUTED);
        }
    }
}
