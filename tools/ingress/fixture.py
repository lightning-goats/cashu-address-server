"""Record the original request target in a disposable UNIX-socket origin."""
from http.server import BaseHTTPRequestHandler
import json
from socketserver import UnixStreamServer
import sys

socket, role = sys.argv[1:]


class Request(BaseHTTPRequestHandler):
    def do_GET(self):
        raw = json.dumps({
            "role": role,
            "path": self.path,
            "method": self.command,
        }).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(raw)

    do_HEAD = do_GET
    do_POST = do_GET

    def log_message(self, *_):
        pass


with UnixStreamServer(socket, Request) as origin:
    origin.serve_forever()
