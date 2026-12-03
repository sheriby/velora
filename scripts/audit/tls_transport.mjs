// 使用应用实际链接的 reqwest 构件验证本地 TLS、HTTP/2 和 CONNECT，测试根仅交给本次客户端。
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { createSecureServer } from 'node:http2'
import { createServer as createProxy } from 'node:http'
import { connect } from 'node:net'
import { once } from 'node:events'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'

const execute = promisify(execFile)
const [messages, destination] = process.argv.slice(2)
assert(messages && destination, '用法：node scripts/audit/tls_transport.mjs <Cargo JSON 构建记录> <结果.json>')
const source = await readFile(messages, 'utf8')
const artifacts = source.trim().split('\n').map(line => JSON.parse(line))
const reqwest = artifacts.find(item => item.target?.name === 'reqwest' && item.filenames.some(file => file.endsWith('.rlib')))
assert(reqwest?.features.includes('http2'), '需要 Velora 构建中启用 HTTP/2 的 reqwest')
const library = reqwest.filenames.find(file => file.endsWith('.rlib'))
const directory = await mkdtemp(path.join(tmpdir(), 'velora-tls-'))
const probe = path.join(directory, 'probe')
const requests = []
const tunnels = []
let server, proxy
try {
  await writeFile(path.join(directory, 'extensions'), 'subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n')
  for (const args of [
    ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-subj', '/CN=Velora Test CA', '-keyout', 'ca.key', '-out', 'ca.pem'],
    ['req', '-newkey', 'rsa:2048', '-nodes', '-subj', '/CN=localhost', '-keyout', 'server.key', '-out', 'server.csr'],
    ['x509', '-req', '-in', 'server.csr', '-CA', 'ca.pem', '-CAkey', 'ca.key', '-CAcreateserial', '-days', '1', '-extfile', 'extensions', '-out', 'server.pem'],
  ]) await execute('openssl', args, { cwd: directory })
  const program = path.join(directory, 'probe.rs')
  await writeFile(program, `
use reqwest::{Certificate, Proxy, Version, blocking::Client};
use std::{env, fs, time::Duration};

fn main() {
    let args: Vec<_> = env::args().collect();
    let root = Certificate::from_pem(&fs::read(&args[1]).unwrap()).unwrap();
    for mode in ["direct", "proxy", "hostname", "untrusted"] {
        let mut builder = Client::builder().no_proxy().timeout(Duration::from_secs(5));
        if mode != "untrusted" { builder = builder.tls_certs_merge([root.clone()]); }
        if mode == "proxy" { builder = builder.proxy(Proxy::all(&args[3]).unwrap()); }
        let host = if mode == "hostname" { "127.0.0.1" } else { "localhost" };
        let result = builder.build().unwrap().get(format!("https://{host}:{}/{mode}", args[2])).send();
        if mode == "hostname" || mode == "untrusted" {
            assert!(result.unwrap_err().is_connect(), "{mode}");
        } else {
            let response = result.unwrap().error_for_status().unwrap();
            assert_eq!(response.version(), Version::HTTP_2);
            assert_eq!(response.text().unwrap(), mode);
        }
    }
}`)
  await execute('rustc', [program, '--edition', '2024', '-C', 'lto', '-C', 'opt-level=2', '-C', 'codegen-units=1', '-L', 'dependency=' + path.dirname(library), '--extern', 'reqwest=' + library, '-o', probe])
  server = createSecureServer({
    key: await readFile(path.join(directory, 'server.key')),
    cert: await readFile(path.join(directory, 'server.pem')),
    allowHTTP1: false,
  })
  server.on('stream', (stream, headers) => {
    const mode = headers[':path'].slice(1)
    requests.push({ mode, alpn: stream.session.socket.alpnProtocol })
    stream.respond({ ':status': 200 })
    stream.end(mode)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const port = server.address().port
  proxy = createProxy()
  proxy.on('connect', (request, client, head) => {
    assert.equal(request.url, 'localhost:' + port)
    tunnels.push(request.method)
    const upstream = connect(port, '127.0.0.1', () => {
      client.write('HTTP/1.1 200 Connection established\r\n\r\n')
      if (head.length) upstream.write(head)
      client.pipe(upstream).pipe(client)
    })
    client.on('error', () => upstream.destroy())
    upstream.on('error', () => client.destroy())
  })
  proxy.listen(0, '127.0.0.1')
  await once(proxy, 'listening')
  await execute(probe, [path.join(directory, 'ca.pem'), String(port), 'http://127.0.0.1:' + proxy.address().port], { timeout: 30000 })
  assert.deepEqual(requests, [{ mode: 'direct', alpn: 'h2' }, { mode: 'proxy', alpn: 'h2' }])
  assert.deepEqual(tunnels, ['CONNECT'])
  const report = { 平台: process.platform + '-' + process.arch, Rust: (await execute('rustc', ['-V'])).stdout.trim(),
    构件: reqwest.package_id, 特性: reqwest.features, 构件SHA256: createHash('sha256').update(await readFile(library)).digest('hex'),
    服务端请求: requests, 代理连接: tunnels, 错误主机名: '连接失败，未发送 HTTP 请求', 未信任根: '连接失败，未发送 HTTP 请求' }
  await writeFile(destination, JSON.stringify(report, null, 2) + '\n')
} finally {
  proxy?.close()
  server?.close()
  await rm(directory, { recursive: true, force: true })
}
