import { createHash } from "node:crypto";
import * as k8s from "@pulumi/kubernetes";
import * as pulumi from "@pulumi/pulumi";
import { APP_VERSION, IMAGE } from "./versions.ts";

const NAME = "photowalker-auth";
const PORT = 8080;

/** The image's user: `nobody`. */
const UID = 65534;

/** A hostname to publish; the Service answering it is `<service>-service`. */
export type Route = { service: string; hostname: string };

/** What the deployer gets back. */
export type Deployed = { routes: Route[] };

export type PhotowalkerAuthConf = {
  /** From strava.com/settings/api. */
  clientId: pulumi.Input<string>;
  clientSecret: pulumi.Input<string>;
  nodeSelector?: Record<string, string>;
  /**
   * Which nodes may hold the secret. A node can change its own labels but not
   * its name, so where one of them is less trusted, match `metadata.name` here
   * rather than a label in `nodeSelector`.
   */
  affinity?: k8s.types.input.core.v1.Affinity;
};

/**
 * Signs photowalker's users in to Strava with the app's secret, which only this
 * pod holds.
 *
 * It keeps nothing, so a restart loses nobody's sign-in. Its egress is DNS and
 * HTTPS to the public internet: Strava has no fixed addresses to name.
 *
 * No Ingress: the deployer routes `hostname` to the Service, and limits callers
 * where it does.
 */
export function createPhotowalkerAuth(
  provider: k8s.Provider,
  namespace: pulumi.Input<string>,
  hostname: string,
  conf: PhotowalkerAuthConf,
): Deployed {
  const options = { provider };
  const selectorLabels = { "app.kubernetes.io/name": NAME, "app.kubernetes.io/instance": NAME };
  const labels = {
    ...selectorLabels,
    "app.kubernetes.io/version": APP_VERSION,
    "app.kubernetes.io/managed-by": "pulumi",
  };

  const secret = new k8s.core.v1.Secret(
    NAME,
    {
      metadata: { name: NAME, namespace, labels },
      stringData: { "client-secret": conf.clientSecret },
    },
    options,
  );

  new k8s.apps.v1.Deployment(
    NAME,
    {
      metadata: { name: NAME, namespace, labels },
      spec: {
        replicas: 1,
        selector: { matchLabels: selectorLabels },
        template: {
          metadata: {
            labels: selectorLabels,
            // Read once, at start, so a new secret replaces the pod.
            annotations: {
              "photowalker.blit.cc/client-secret": pulumi
                .output(conf.clientSecret)
                .apply((text) => createHash("sha256").update(text).digest("hex")),
            },
          },
          spec: {
            nodeSelector: conf.nodeSelector,
            affinity: conf.affinity,
            // Its Services would only add variables nothing reads.
            enableServiceLinks: false,
            automountServiceAccountToken: false,
            containers: [
              {
                name: NAME,
                image: IMAGE,
                ports: [{ name: "http", containerPort: PORT }],
                env: [
                  { name: "STRAVA_CLIENT_ID", value: conf.clientId },
                  {
                    name: "STRAVA_CLIENT_SECRET",
                    valueFrom: {
                      secretKeyRef: {
                        name: secret.metadata.name,
                        key: "client-secret",
                      },
                    },
                  },
                ],
                readinessProbe: {
                  httpGet: { path: "/healthz", port: "http" },
                  periodSeconds: 10,
                },
                livenessProbe: {
                  httpGet: { path: "/healthz", port: "http" },
                  periodSeconds: 30,
                },
                resources: {
                  requests: { cpu: "10m", memory: "16Mi" },
                  limits: { memory: "256Mi" },
                },
                securityContext: {
                  allowPrivilegeEscalation: false,
                  seccompProfile: { type: "RuntimeDefault" },
                  // Listens on 8080, writes nothing to disk, shells out to
                  // nothing.
                  capabilities: { drop: ["ALL"] },
                  readOnlyRootFilesystem: true,
                  runAsNonRoot: true,
                  runAsUser: UID,
                  runAsGroup: UID,
                },
              },
            ],
          },
        },
      },
    },
    options,
  );

  new k8s.core.v1.Service(
    `${NAME}-service`,
    {
      metadata: { name: `${NAME}-service`, namespace, labels },
      spec: {
        selector: selectorLabels,
        ports: [{ port: 80, protocol: "TCP", targetPort: PORT }],
      },
    },
    options,
  );

  new k8s.networking.v1.NetworkPolicy(
    `${NAME}-netpol`,
    {
      metadata: { name: NAME, namespace, labels },
      spec: {
        podSelector: { matchLabels: selectorLabels },
        policyTypes: ["Ingress", "Egress"],
        // Traefik only, which is where callers are limited. Kubelet probes
        // need no rule, since Cilium admits the local host.
        ingress: [
          {
            from: [
              {
                podSelector: {
                  matchLabels: { "app.kubernetes.io/name": "traefik" },
                },
              },
            ],
            ports: [{ protocol: "TCP", port: PORT }],
          },
        ],
        egress: [
          {
            to: [
              {
                namespaceSelector: {
                  matchLabels: { "kubernetes.io/metadata.name": "kube-system" },
                },
              },
            ],
            ports: [
              { protocol: "UDP", port: 53 },
              { protocol: "TCP", port: 53 },
            ],
          },
          // Strava: HTTPS to the public internet, nothing private.
          {
            to: [
              {
                ipBlock: {
                  cidr: "0.0.0.0/0",
                  except: ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "100.64.0.0/10"],
                },
              },
            ],
            ports: [{ protocol: "TCP", port: 443 }],
          },
        ],
      },
    },
    options,
  );

  return { routes: [{ service: NAME, hostname }] };
}
