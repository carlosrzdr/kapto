// SPDX-License-Identifier: Apache-2.0

// Makes the container named on the command line in the Azurite server at
// `http://azurite:10000`, signed with the emulator's well-known account and
// key, which guard nothing but the test server. One already there is left
// as it is. Run by Node.js inside Azurite's own image, which has no other
// client: see `azurite-container` in compose.yaml.

const crypto = require("node:crypto");
const http = require("node:http");

const account = "devstoreaccount1";
const key = "Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==";
const container = process.argv[2];
const date = new Date().toUTCString();
const version = "2021-08-06";

// Shared Key authorisation: the request's verb, its empty standard
// headers, its `x-ms-` headers and the resource, signed with the key.
// Azurite takes the account in the path, so it appears twice.
const signed = [
  "PUT",
  ...Array(11).fill(""),
  `x-ms-date:${date}\nx-ms-version:${version}`,
  `/${account}/${account}/${container}\nrestype:container`,
].join("\n");
const signature = crypto.createHmac("sha256", Buffer.from(key, "base64")).update(signed, "utf8").digest("base64");

const request = http.request(
  {
    host: "azurite",
    port: 10000,
    method: "PUT",
    path: `/${account}/${container}?restype=container`,
    headers: {
      "x-ms-date": date,
      "x-ms-version": version,
      "Content-Length": 0,
      Authorization: `SharedKey ${account}:${signature}`,
    },
  },
  (answer) => {
    console.log(`container ${container}: ${answer.statusCode}`);
    process.exit(answer.statusCode === 201 || answer.statusCode === 409 ? 0 : 1);
  },
);
request.on("error", (error) => {
  console.error(`container ${container}: ${error.message}`);
  process.exit(1);
});
request.end();
