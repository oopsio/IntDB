use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Db = Arc<Mutex<HashMap<String, String>>>;
const CHUNK_SIZE: usize = 5000;

fn main() {
    let db_path = setup_directory();
    let initial_data = load_from_chunks(&db_path);
    let db: Db = Arc::new(Mutex::new(initial_data));

    let listener = TcpListener::bind("127.0.0.1:3000").expect("Failed to bind");
    println!("[SERVER] Admin UI: http://127.0.0.1:3000");

    for stream in listener.incoming() {
        if let Ok(stream) = stream {
            handle_connection(stream, Arc::clone(&db), db_path.clone());
        }
    }
}

fn setup_directory() -> PathBuf {
    let mut path = home::home_dir().expect("Home not found");
    path.push(".intdb");
    path.push("store");
    fs::create_dir_all(&path).ok();
    path
}

fn save_to_chunks(path: &PathBuf, data: &HashMap<String, String>) {
    let json = serde_json::to_vec(data).unwrap();
    let _ = fs::remove_dir_all(path);
    let _ = fs::create_dir_all(path);
    for (i, chunk) in json.chunks(CHUNK_SIZE).enumerate() {
        let compressed = zstd::encode_all(chunk, 3).unwrap();
        fs::write(path.join(format!("{}.zst", i)), compressed).ok();
    }
    println!("[DISK] Saved state to chunks.");
}

fn load_from_chunks(path: &PathBuf) -> HashMap<String, String> {
    let mut all_bytes = Vec::new();
    let mut i = 0;
    while let Ok(comp) = fs::read(path.join(format!("{}.zst", i))) {
        if let Ok(decomp) = zstd::decode_all(&comp[..]) {
            all_bytes.extend(decomp);
        }
        i += 1;
    }
    if all_bytes.is_empty() {
        return HashMap::new();
    }
    serde_json::from_slice(&all_bytes).unwrap_or_default()
}

fn handle_connection(mut stream: TcpStream, db: Db, path: PathBuf) {
    let mut buffer = [0; 8192];
    let _ = stream.read(&mut buffer);
    let req = String::from_utf8_lossy(&buffer);

    if req.starts_with("GET / ") {
        let data = db.lock().unwrap();
        let mut rows = String::new();
        for (k, v) in data.iter() {
            rows.push_str(&format!(
                "<tr class='data-row'><td>{}</td><td>{}</td><td><button class='btn-danger' onclick=\"del('{}')\">Delete</button></td></tr>", k, v, k
            ));
        }

        let html = format!(
            r#"
<!DOCTYPE html>
<html>
<head>
    <title>Rust KV Admin</title>
    <style>
        body {{ font-family: sans-serif; background: #f5f5f5; padding: 20px; }}
        .wrapper {{ width: 700px; margin: 0 auto; background: #fff; border: 1px solid #ccc; border-radius: 4px; }}
        .header {{ background: linear-gradient(#fff, #e6e6e6); padding: 10px 20px; border-bottom: 1px solid #d4d4d4; }}
        .content {{ padding: 20px; }}
        .form-panel {{ margin-bottom: 20px; padding-bottom: 15px; border-bottom: 1px dotted #ccc; }}
        input {{ border: 1px solid #ccc; border-radius: 3px; padding: 6px; }}
        button {{ background: #0074cc; color: white; border: 1px solid #0044cc; border-radius: 4px; padding: 5px 12px; cursor: pointer; }}
        table {{ width: 100%; border-collapse: collapse; font-size: 13px; }}
        th, td {{ border: 1px solid #ddd; padding: 8px; text-align: left; }}
        .btn-danger {{ background: #da4f49; }}
    </style>
</head>
<body>
    <div class="wrapper">
        <div class="header"><h1>Rust KV Database</h1></div>
        <div class="content">
            <div class="form-panel">
                <input id="search" onkeyup="filter()" placeholder="Search keys...">
                <hr>
                <input id="k" placeholder="Key"> <input id="v" placeholder="Value">
                <button onclick="save()">Save</button>
            </div>
            <table id="db-table">
                <thead><tr><th>Key</th><th>Value</th><th>Actions</th></tr></thead>
                <tbody>{}</tbody>
            </table>
        </div>
    </div>
    <script>
        function filter() {{
            let input = document.getElementById('search').value.toLowerCase();
            let rows = document.querySelectorAll('.data-row');
            rows.forEach(row => {{
                let key = row.cells[0].innerText.toLowerCase();
                row.style.display = key.includes(input) ? '' : 'none';
            }});
        }}
        async function save() {{
            const k = document.getElementById('k').value;
            const v = document.getElementById('v').value;
            await fetch(`/save?k=${{encodeURIComponent(k)}}&v=${{encodeURIComponent(v)}}`);
            location.reload();
        }}
        async function del(key) {{
            await fetch(`/delete?k=${{encodeURIComponent(key)}}`);
            location.reload();
        }}
    </script>
</body>
</html>"#,
            rows
        );
        send_response(stream, "200 OK", "text/html", &html);
    } else if req.contains("GET /save") {
        {
            let params = req.split_whitespace().nth(1).unwrap_or("");
            let query = params.split('?').nth(1).unwrap_or("");
            let mut k = String::new();
            let mut v = String::new();
            for part in query.split('&') {
                {
                    if part.starts_with("k=") {
                        {
                            k = part[2..].replace("%20", " ");
                        }
                    }
                    if part.starts_with("v=") {
                        {
                            v = part[2..].replace("%20", " ");
                        }
                    }
                }
            }
            if !k.is_empty() {
                {
                    let mut data = db.lock().unwrap();
                    data.insert(k, v);
                    save_to_chunks(&path, &data);
                }
            }
            send_response(stream, "200 OK", "text/plain", "OK");
        }
    } else if req.contains("GET /delete") {
        {
            let params = req.split_whitespace().nth(1).unwrap_or("");
            let query = params.split('?').nth(1).unwrap_or("");
            let key = query.replace("k=", "").replace("%20", " ");
            let mut data = db.lock().unwrap();
            data.remove(&key);
            save_to_chunks(&path, &data);
            send_response(stream, "200 OK", "text/plain", "OK");
        }
    }
}

fn send_response(mut stream: TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\r\n{}",
        status,
        content_type,
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
}
