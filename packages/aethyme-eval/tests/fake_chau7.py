"""A minimal Chau7 MCP endpoint over HTTP, recording the calls it gets."""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        server = self.server
        if server.drop > 0 and body["method"] == "tools/call":
            server.drop -= 1
            self.send_error(502)
            return
        result = {}
        if body["method"] == "tools/call":
            name, arguments = body["params"]["name"], body["params"]["arguments"]
            server.calls.append((name, arguments, self.headers["Mcp-Session-Id"]))
            result = {"structuredContent": server.replies.get(name, {"tab_id": "tab-1"})}
        data = json.dumps({"jsonrpc": "2.0", "id": body.get("id"), "result": result}).encode()
        self.send_response(200)
        self.send_header("Mcp-Session-Id", f"s{len(server.calls)}-{body['method']}")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def serve(config_path):
    """Start the server and write a Chau7 configuration that points at it."""
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.calls, server.replies, server.drop = [], {}, 0
    threading.Thread(target=server.serve_forever, daemon=True).start()
    config_path.write_text(
        json.dumps(
            {
                "mcpServers": {
                    "chau7": {
                        "url": f"http://127.0.0.1:{server.server_port}/mcp",
                        "headers": {"Authorization": "Bearer ${FAKE_CHAU7_TOKEN}"},
                    }
                }
            }
        )
    )
    return server
