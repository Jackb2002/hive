import http.server, time
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.send_header('Content-Type','text/event-stream'); self.send_header('Cache-Control','no-cache'); self.end_headers()
        for i in range(20):
            self.wfile.write(f"event: tick\ndata: {{\"n\":{i},\"t\":{time.time():.3f}}}\n\n".encode()); self.wfile.flush(); time.sleep(0.5)
    def log_message(self,*a): pass
http.server.ThreadingHTTPServer(('127.0.0.1',7499),H).serve_forever()
