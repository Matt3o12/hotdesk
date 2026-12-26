//! What a browser shows if a name leads nowhere

use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    time::{Duration, Instant},
};

/// How long the client may take for the whole answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// An answer that says why there is nothing else
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    /// Such as `404 Not Found`
    pub status: &'static str,
    pub reason: String,
    /// The addresses that exist. Only for whoever may know them.
    pub links: Vec<String>,
}

impl Page {
    /// Answers the request on this connection, whatever it was, and ends the connection. Only waits for a short time.
    pub fn send(&self, mut client: &TcpStream) -> io::Result<()> {
        let end = Instant::now() + PATIENCE;
        client.set_write_timeout(Some(PATIENCE))?;
        client.write_all(self.render().as_bytes())?;
        client.shutdown(Shutdown::Write)?;
        // If something stays unread, the client sees a reset and maybe not the answer.
        let mut buffer = [0; 4096];
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            // On macOS, this fails once both sides have finished. What the client has sent before still has to be read,
            // and without having to wait for it.
            let _ = client.set_read_timeout(Some(left));
            if client.read(&mut buffer)? == 0 {
                return Ok(());
            }
        }
    }

    fn render(&self) -> String {
        let mut body = format!(
            "<!doctype html>\n<title>hotdesk</title>\n<p>hotdesk: {}</p>\n",
            escape(&self.reason)
        );
        if !self.links.is_empty() {
            body.push_str("<ul>\n");
            for link in &self.links {
                let link = escape(link);
                let _ = writeln!(body, "<li><a href=\"{link}\">{link}</a></li>");
            }
            body.push_str("</ul>\n");
        }
        // Other websites can neither show it nor use anything of it.
        format!(
            "HTTP/1.1 {}\r\n\
             Content-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\n\
             Content-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\n\
             Cross-Origin-Resource-Policy: same-origin\r\n\
             X-Content-Type-Options: nosniff\r\n\
             Cache-Control: no-store\r\n\
             Connection: close\r\n\r\n{body}",
            self.status,
            body.len()
        )
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread::spawn};

    fn page(links: &[&str]) -> Page {
        Page {
            status: "404 Not Found",
            reason: "there is no <session>".to_owned(),
            links: links.iter().map(ToString::to_string).collect(),
        }
    }

    #[test]
    fn the_answer_arrives_although_more_was_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(&vec![b'a'; 100_000]).unwrap();
        let sender = spawn(move || page(&["http://a"]).send(&server));
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        drop(client);
        sender.join().unwrap().unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 404 Not Found\r\n"), "{head}");
        let length = format!("\r\nContent-Length: {}\r\n", body.len());
        assert!(head.contains(&length), "{head}");
        assert!(body.contains("no &lt;session&gt;</p>"), "{body}");
        assert!(body.contains("<a href=\"http://a\">http://a</a>"), "{body}");
    }

    #[test]
    fn a_client_that_has_finished_gets_the_whole_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(&[b'a'; 10_000]).unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        // Until the other side knows
        std::thread::sleep(Duration::from_millis(50));
        page(&[]).send(&server).unwrap();
        drop(server);
        // Otherwise, it would already have the answer when the reset comes.
        std::thread::sleep(Duration::from_millis(50));
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.ends_with("</p>\n"), "{answer}");
    }

    #[test]
    fn links_are_only_there_if_somebody_may_know_them() {
        assert!(!page(&[]).render().contains("<li>"));
        assert!(page(&["\"><script>"]).render().contains("&quot;&gt;"));
    }

    #[test]
    fn a_client_that_never_ends_is_left_alone() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        let start = Instant::now();
        let _ = page(&[]).send(&server);
        assert!(start.elapsed() < PATIENCE * 2);
    }
}
