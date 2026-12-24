import { readFileSync } from "node:fs";
import * as k8s from "@pulumi/kubernetes";
import * as pulumi from "@pulumi/pulumi";
import { expect, it } from "vitest";
import { createPhotowalkerAuth } from "./photowalker-auth.ts";
import { APP_VERSION } from "./versions.ts";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

const made: pulumi.runtime.MockResourceArgs[] = [];
await pulumi.runtime.setMocks({
  newResource: (args) => {
    made.push(args);
    return { id: args.name, state: args.inputs };
  },
  call: () => ({}),
});

it("keeps the secret out of everything but the Secret", async () => {
  const { routes } = createPhotowalkerAuth(new k8s.Provider("test"), "default", "photowalker.example.com", {
    clientId: "12",
    clientSecret: pulumi.secret("hush"),
  });
  await pulumi.runtime.disconnect();
  const kinds = made.filter((args) => JSON.stringify(args.inputs).includes("hush")).map((args) => args.type);
  expect(kinds).toEqual(["kubernetes:core/v1:Secret"]);
  const service = made.find((args) => args.type === "kubernetes:core/v1:Service");
  expect(service?.inputs.metadata.name).toBe(`${routes[0]?.service}-service`);
});

it("deploys the image of its own version", () => {
  expect(JSON.parse(read("../package.json")).version).toBe(APP_VERSION);
  expect(read("../../../Cargo.toml")).toContain(`\nversion = "${APP_VERSION}"\n`);
});
