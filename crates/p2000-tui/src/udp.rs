use anyhow::{ensure, Result};
use p2000_model::Message;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};

pub struct Uit {
    socket: UdpSocket,
    pub doel: SocketAddrV4,
    pub aan: bool,
    pub verzonden: u64,
    pub fouten: u64,
}

impl Uit {
    pub fn nieuw(doel: SocketAddrV4, bron: Ipv4Addr, aan: bool) -> Result<Self> {
        let ip = doel.ip();
        ensure!(doel.port() != 0 && (ip.is_broadcast() || ip.is_private() || ip.is_loopback()),
            "gebruik een lokaal IPv4-broadcastadres en een poort groter dan nul");
        let socket = UdpSocket::bind((bron,0))?;
        socket.set_broadcast(true)?;
        socket.set_ttl(1)?;
        socket.set_nonblocking(true)?;
        Ok(Self { socket, doel, aan, verzonden: 0, fouten: 0 })
    }

    pub fn bericht(&mut self, m: &Message) {
        if !self.aan { return; }
        let ok = serde_json::to_vec(m).ok().is_some_and(|b|
            b.len() <= 65507 && self.socket.send_to(&b,self.doel).is_ok_and(|n| n == b.len()));
        if ok { self.verzonden += 1; } else { self.fouten += 1; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lokale_broadcast() -> Result<()> {
        let rx = UdpSocket::bind((Ipv4Addr::UNSPECIFIED,0))?;
        rx.set_read_timeout(Some(std::time::Duration::from_secs(2)))?;
        let doel = SocketAddrV4::new(Ipv4Addr::new(127,255,255,255),rx.local_addr()?.port());
        let mut uit = Uit::nieuw(doel,Ipv4Addr::LOCALHOST,true)?;
        let m: Message = serde_json::from_value(serde_json::json!({"node":"rtl","received_at":"2026-01-01T12:00:00Z",
            "msg":"oefening loopback","discipline":"onbekend","prio":"unknown","capcodes":[123]}))?;
        uit.bericht(&m);
        let mut buf = [0;2048];
        let (n,bron) = rx.recv_from(&mut buf)?;
        assert!(bron.ip().is_loopback());
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&buf[..n])?,serde_json::to_value(m)?);
        Ok(())
    }

    #[test]
    fn alleen_bij_inschakeling() -> Result<()> {
        let rx = UdpSocket::bind((Ipv4Addr::LOCALHOST,0))?;
        rx.set_read_timeout(Some(std::time::Duration::from_secs(1)))?;
        let mut uit = Uit::nieuw(SocketAddrV4::new(Ipv4Addr::LOCALHOST,rx.local_addr()?.port()),Ipv4Addr::LOCALHOST,false)?;
        let mut m: Message = serde_json::from_value(serde_json::json!({"node":"rtl","received_at":"2026-01-01T12:00:00Z",
            "msg":"verzonnen oefening","discipline":"onbekend","prio":"unknown","cycle":1,"capcodes":[123]}))?;
        uit.bericht(&m);
        m.page.msg = "tweede oefening".into();
        uit.aan = true;
        uit.bericht(&m);
        let mut buf = [0;2048];
        let n = rx.recv(&mut buf)?;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&buf[..n])?,serde_json::to_value(m)?);
        assert_eq!((uit.verzonden,uit.fouten),(1,0));
        assert!(Uit::nieuw("192.0.2.255:5000".parse()?,Ipv4Addr::UNSPECIFIED,true).is_err());
        Ok(())
    }
}
