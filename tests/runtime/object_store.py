"""Loopback object storage fixture. No external credentials or network needed."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from threading import Thread
from unittest.mock import patch
from urllib.parse import unquote, urlsplit


@contextmanager
def object_store(folder):
    requests = []

    class Store(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            path = unquote(urlsplit(self.path).path)
            name = path.rsplit("/", 1)[-1]
            auth = self.headers.get("Authorization", "")
            scheme = auth.partition(" ")[0]
            requests.append((path, scheme))
            if not (auth.startswith("AWS4-HMAC-SHA256 Credential=fixture/") or
                    auth == "Bearer local-token" or auth.startswith("OSS fixture:")):
                return self.send_error(403)
            file = folder / name
            if "/bucket/" not in path or not file.is_file():
                return self.send_error(404)
            data = file.read_bytes()
            self.send_response(200)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    with ThreadingHTTPServer(("127.0.0.1", 0), Store) as server:
        endpoint = f"http://127.0.0.1:{server.server_port}"
        worker = Thread(target=server.serve_forever, args=(0.05,))
        worker.start()
        try:
            with patch.dict(os.environ, CODEL_FILE_S3_ENDPOINT=endpoint, AWS_REGION="us-east-1",
                            AWS_ACCESS_KEY_ID="fixture", AWS_SECRET_ACCESS_KEY="fixture-secret",
                            AWS_EC2_METADATA_DISABLED="true", CODEL_FILE_GCS_ENDPOINT=endpoint,
                            CODEL_FILE_GCS_TOKEN="local-token", CODEL_FILE_OSS_ENDPOINT=endpoint,
                            CODEL_FILE_OSS_ADDRESSING_STYLE="path", ALIBABA_CLOUD_ACCESS_KEY_ID="fixture",
                            ALIBABA_CLOUD_ACCESS_KEY_SECRET="fixture-secret", NO_PROXY="127.0.0.1"):
                yield requests
        finally:
            server.shutdown()
            worker.join()
