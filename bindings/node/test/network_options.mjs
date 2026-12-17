// The proxy and ignoreHTTPSErrors page options against real servers: a forward proxy that
// answers for a made-up host, and an HTTPS server with a self-signed certificate. Only the
// CDP call behind ignoreHTTPSErrors had a test; the binding options had none.
import assert from 'node:assert/strict'
import { once } from 'node:events'
import http from 'node:http'
import https from 'node:https'
import fluxwright from '../addon.js'

// Self-signed for CN and IP SAN 127.0.0.1, valid until 2126. Test-only: no secret.
const KEY = `-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQClDqak8l7b1m04
I+HlYc+XmfELWOeAqnU9GhtamGnYMhizDg/DMDal3KXVKDsYKvAhMVI/jKKKxWZ1
YHji/7u+WF8iVBCeefWaTj/ke3EMvbnXe60NJV/6e+psFkDv0BcgUpLE+BDhfFcJ
Pbc0LSGyv4A6MN4qFluZsO1Id/T8k/Y3qPoWynLQTb2PF3xd4AjJIBz3XaJXWozy
I/PYpIaCmFHODcoPAFS9jIe+CYJmJkle4CJQfH/fUV+j/ZOy+u29PPE056MEIumH
1C3Oy3RPFlY7fgEDrZ4+G8fcR6lKpCuFsXSfPUnEjegwgRkklfZWQWzxvl6n9AH5
YwGyVwErAgMBAAECggEAPXRsBYQcX3vB5KIvjGlTkp2FivUKFPTie+KJhryyxAU6
/wfgRIth/XVe5TN6dTAfgixL9E9XgZWn5VILEHGpJGDg4vYrzeWY1WAHF/oCCH1n
gVyR/RAKYUfb62yJtwBia+1yqhW2q03RViZ9XNbk8hmtE314anEyn9GpN086jwOq
/tW/4vL82UDqHQD+Tb6hD1XVRKEE9WRAHqtiichyBdx5+Zg8rwpbWCDckJzDrqgI
ZGyoTP9gaE8fqvm1aokGT5B1OFoLIHf72GGG5cX63QEdbeblAS8MHNpdRHPXcVNs
o4KgCiDZLgpatt51dgsD4ZLxwE2zM1LR1DUJqtYuIQKBgQDVSeKd8jYyRTs/TA1R
ooCFCTa82mX1TeRsCSx13FivZS5LieuAwJCFq18dNNZVDIF4kF71YknWswic4uYK
vsVzJfmOIiReyToDJGzFzu96ZEXRQTWDP4Nssbg5X9HHnnVvDjPBg9iXXwhZ0b8Y
ADi1iK5cju6xS8noRzLuYmSRUQKBgQDGHDZbt0VT4FaOsTVgrmq+ElKOPSbplA+P
PPdFBq7RZNWNYkCf3ihbzBUXAlcgxD/ou5EwL7hLsrnAypUqQZlhHJRcl3RzR081
Ym9QVpe+gTgV8oFzLf2iMgAuWFvHtGYRbTTqS1GxmbM/pqn0a9ZFnMU698YFFAEs
A4IA/uRruwKBgAPxxdsd65qqZRoakfR8iNvs+7IqZ9BNjHfjA4t6c7lqqZyEBHLx
HLscHDoyC/SusoZERT1MgAkUbohYOeDg/k3O2fqi7wFBv2znc4uE9DDTQedIyXCP
8CJGdx24g+ypJYrUPGjLw2mpPEJM+re66VGSIYdcrVViDW3aQzrdXvbBAoGAYi1N
CvqyErUUcDaFu1n0cCloXDEV/Z9wbo3KBJ0hOYf9BMnyOMfBvGxQ70wrnYNkIJQD
iZu8e1chEtfSQFSuDCA7rf8oqJBoQo57l5ayMKidANNjL49VKHIbANys7zUJeA1k
sc+NtrPyztJrW0OttmXQoD52FcIqKoO6g3/N900CgYEA1LN8lLKzURuOnlb1stPZ
8OvqCPMJ5TSqP2GVxGlofPT2PqkCVvlmnMp1Kx2kEXSzuBVoCw2xJtB//iK+UBMa
Tr3icasUWnkVBORuSbbZd53aIUodG0WYoNL5Rotf2lsttxv1lAirMUYw/eWMkjJb
ip9urfxC0p/b5kYvUp5gR7o=
-----END PRIVATE KEY-----`
const CERT = `-----BEGIN CERTIFICATE-----
MIIDHDCCAgSgAwIBAgIUFcQlftq6dcRVZObIjtBMJ05ENuQwDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJMTI3LjAuMC4xMCAXDTI2MTIwMTEyNTc1OFoYDzIxMjYx
MTA3MTI1NzU4WjAUMRIwEAYDVQQDDAkxMjcuMC4wLjEwggEiMA0GCSqGSIb3DQEB
AQUAA4IBDwAwggEKAoIBAQClDqak8l7b1m04I+HlYc+XmfELWOeAqnU9GhtamGnY
MhizDg/DMDal3KXVKDsYKvAhMVI/jKKKxWZ1YHji/7u+WF8iVBCeefWaTj/ke3EM
vbnXe60NJV/6e+psFkDv0BcgUpLE+BDhfFcJPbc0LSGyv4A6MN4qFluZsO1Id/T8
k/Y3qPoWynLQTb2PF3xd4AjJIBz3XaJXWozyI/PYpIaCmFHODcoPAFS9jIe+CYJm
Jkle4CJQfH/fUV+j/ZOy+u29PPE056MEIumH1C3Oy3RPFlY7fgEDrZ4+G8fcR6lK
pCuFsXSfPUnEjegwgRkklfZWQWzxvl6n9AH5YwGyVwErAgMBAAGjZDBiMB0GA1Ud
DgQWBBTgKQNgVR01w4HJQPDTQ2MqznXENTAfBgNVHSMEGDAWgBTgKQNgVR01w4HJ
QPDTQ2MqznXENTAPBgNVHRMBAf8EBTADAQH/MA8GA1UdEQQIMAaHBH8AAAEwDQYJ
KoZIhvcNAQELBQADggEBAJ2EO3LkQWogyOBnq8XObACDONRzeE19JQFdKBIIsF5m
/ILOfnTZWNe7U0b8ZYn/tPT7dNBOMx9dtn5aCDjUMdqIel2pk0Vu7aYKqhteoR3Y
rBawA4Oa05un6BpoP+Z1U8RD1Fl5R+4ADSaShr+sXCFsoXscvJCA4O35flnqNGia
yR8SBjJXGCz8kqvyt4sV7op33hLzWksSIF6YOO5dQbMzTI5KyBFCuldde1Fcsdsg
jawOwMdL1Vd6jEFcDt409CXd1eTwKYTzOMkZ0KVw71cRmGoXgqbeUxr7Ao5h8Txa
ZMehEe+qVrP2hV2o7bKj1MWxflT1kgsdr6yoLEYwyiA=
-----END CERTIFICATE-----`

// Chrome sends a forward proxy absolute-form requests (`GET http://host/path`).
const proxied = []
const proxy = http.createServer((req, res) => {
  proxied.push(req.url)
  res.setHeader('Content-Type', 'text/html')
  res.end('<title>via-proxy</title>')
})
proxy.listen(0, '127.0.0.1')
await once(proxy, 'listening')
proxy.unref()

const tls = https.createServer({ key: KEY, cert: CERT }, (req, res) => {
  res.setHeader('Content-Type', 'text/html')
  res.end('<title>self-signed</title>')
})
tls.listen(0, '127.0.0.1')
await once(tls, 'listening')
tls.unref()
const tlsUrl = `https://127.0.0.1:${tls.address().port}/`

const browser = await fluxwright.chromium.launch({ maxBrowsers: 1 })
try {
  // A host only the proxy can answer for.
  const viaProxy = await browser.newPage({ proxy: { server: `http://127.0.0.1:${proxy.address().port}` } })
  await viaProxy.goto('http://fluxwright-proxy.test/page')
  assert.equal(await viaProxy.title(), 'via-proxy')
  assert.ok(proxied.includes('http://fluxwright-proxy.test/page'), JSON.stringify(proxied))
  await viaProxy.close()

  const strict = await browser.newPage()
  await assert.rejects(strict.goto(tlsUrl), /CERT/)
  await strict.close()

  const lenient = await browser.newPage({ ignoreHTTPSErrors: true })
  await lenient.goto(tlsUrl)
  assert.equal(await lenient.title(), 'self-signed')
  await lenient.close()

  // One page's ignoreHTTPSErrors must not leak to pages opened after it.
  const strictAgain = await browser.newPage()
  await assert.rejects(strictAgain.goto(tlsUrl), /CERT/)
  await strictAgain.close()
} finally {
  await browser.close()
  proxy.close()
  tls.close()
}
console.log('network_options ok')
