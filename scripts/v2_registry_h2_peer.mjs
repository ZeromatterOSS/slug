import { createSecureServer } from "node:http2";
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const state = resolve(process.argv[2]);
const root = resolve(state, "workspace/registry");
const watched = "/modules/registry_retirement_dep/1.0/MODULE.bazel";
let used = 0;
let sequence = 0;
let held = false;
const ids = new WeakMap();
const event = (line) => {
  const record = line + "\n";
  used += Buffer.byteLength(record);
  if (used > 8192) throw new Error("Registry H2 evidence ceiling");
  appendFileSync(resolve(state, "events"), record);
};
const server = createSecureServer({
  key: readFileSync(resolve(state, "leaf.key")),
  cert: readFileSync(resolve(state, "leaf.pem")),
  allowHTTP1: false,
});
server.on("session", (session) => {
  const id = ++sequence;
  ids.set(session, id);
  event("session " + id);
  session.on("error", () => {});
  session.on("close", () => event("closed " + id));
});
server.on("stream", (stream, headers) => {
  stream.on("error", () => {});
  const path = headers[":path"];
  const id = ids.get(stream.session);
  event("request " + id + " " + path);
  const file = resolve(root, "." + path);
  if (!file.startsWith(root + "/")) {
    stream.respond({":status": 404});
    stream.end();
    return;
  }
  let bytes;
  try {
    bytes = readFileSync(file);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    stream.respond({":status": 404});
    stream.end();
    return;
  }
  if (bytes.length > 8192) throw new Error("unexpected Registry response size");
  stream.respond({":status": 200, "content-length": bytes.length});
  if (path === watched && !held) {
    held = true;
    stream.write(bytes.subarray(0, 1));
    event("held " + id);
  } else {
    stream.end(bytes);
  }
});
writeFileSync(resolve(state, "events"), "", {flag: "wx"});
server.listen(0, "127.0.0.1", () => {
  writeFileSync(resolve(state, "port"), String(server.address().port), {flag: "wx"});
});
