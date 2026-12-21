import http from "node:http";
import { getModel } from "@earendil-works/pi-ai/compat";
import {
  createAgentSession,
  createExtensionRuntime,
  ModelRuntime,
  SessionManager,
  SettingsManager,
} from "@earendil-works/pi-coding-agent";

function sendFrame(frame) {
  process.stdout.write(`${JSON.stringify(frame)}\n`);
}

let nextRequestId = 1;
const pendingHttp = new Map();
const pendingTools = new Map();
let resolveStartTurn = null;
const startTurnPromise = new Promise((resolve) => {
  resolveStartTurn = resolve;
});

function handleHostFrame(frame) {
  switch (frame.type) {
    case "start_turn": {
      if (resolveStartTurn) {
        const fn = resolveStartTurn;
        resolveStartTurn = null;
        fn(frame);
      }
      break;
    }
    case "tool_result": {
      const entry = pendingTools.get(frame.id);
      if (entry) {
        pendingTools.delete(frame.id);
        entry.resolve(frame);
      }
      break;
    }
    case "http_response_head": {
      const res = pendingHttp.get(frame.id);
      if (res && !res.writableEnded) {
        const headers = {};
        if (frame.headers && typeof frame.headers === "object") {
          for (const [k, v] of Object.entries(frame.headers)) {
            const lower = k.toLowerCase();
            if (lower === "transfer-encoding" || lower === "connection") {
              continue;
            }
            headers[k] = v;
          }
        }
        res.writeHead(frame.status || 200, headers);
      }
      break;
    }
    case "http_response_chunk": {
      const res = pendingHttp.get(frame.id);
      if (res && !res.writableEnded && typeof frame.chunk_b64 === "string") {
        res.write(Buffer.from(frame.chunk_b64, "base64"));
      }
      break;
    }
    case "http_response_end": {
      const res = pendingHttp.get(frame.id);
      if (res) {
        pendingHttp.delete(frame.id);
        if (!res.writableEnded) {
          res.end();
        }
      }
      break;
    }
    case "http_response_error": {
      const res = pendingHttp.get(frame.id);
      if (res) {
        pendingHttp.delete(frame.id);
        if (!res.headersSent) {
          res.writeHead(502, { "content-type": "application/json" });
        }
        if (!res.writableEnded) {
          res.end(
            JSON.stringify({
              error: { message: frame.error || "gateway error" },
            }),
          );
        }
      }
      break;
    }
    default:
      break;
  }
}

let stdinRemainder = "";
process.stdin.setEncoding("utf8");
process.stdin.on("end", () => {
  process.exit(0);
});
process.stdin.on("close", () => {
  process.exit(0);
});
process.stdin.on("data", (chunk) => {
  stdinRemainder += chunk;
  let nl = stdinRemainder.indexOf("\n");
  while (nl !== -1) {
    const line = stdinRemainder.slice(0, nl).replace(/\r$/, "");
    stdinRemainder = stdinRemainder.slice(nl + 1);
    if (line.length > 0) {
      try {
        handleHostFrame(JSON.parse(line));
      } catch (err) {
        process.stderr.write(`invalid host frame: ${err?.message || err}\n`);
      }
    }
    nl = stdinRemainder.indexOf("\n");
  }
});

function startLoopbackGatewayBridge() {
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      const chunks = [];
      req.on("data", (c) => chunks.push(c));
      req.on("end", () => {
        const id = nextRequestId++;
        pendingHttp.set(id, res);
        const body = Buffer.concat(chunks);
        const headers = {};
        for (const [k, v] of Object.entries(req.headers)) {
          const lower = k.toLowerCase();
          if (
            lower === "host" ||
            lower === "connection" ||
            lower === "content-length" ||
            lower === "authorization" ||
            lower === "x-api-key" ||
            lower === "x-goog-api-key"
          ) {
            continue;
          }
          if (typeof v === "string") {
            headers[k] = v;
          } else if (Array.isArray(v)) {
            headers[k] = v.join(", ");
          }
        }
        sendFrame({
          type: "http_request",
          id,
          method: req.method || "POST",
          path: req.url || "/",
          headers,
          body_b64: body.toString("base64"),
        });
      });
      req.on("error", () => {
        if (!res.writableEnded) {
          res.destroy();
        }
      });
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      if (!addr || typeof addr === "string") {
        reject(new Error("failed to bind loopback bridge"));
        return;
      }
      resolve({ server, port: addr.port });
    });
  });
}

function defaultApiForProvider(provider) {
  switch (provider) {
    case "anthropic":
      return "anthropic-messages";
    case "google":
      return "google-generative-ai";
    default:
      return "openai-completions";
  }
}

function defaultBasePathForProvider(provider) {
  switch (provider) {
    case "openrouter":
      return "/api/v1";
    case "google":
      return "/v1beta";
    case "anthropic":
      return "";
    default:
      return "/v1";
  }
}

function buildModelForAttempt(provider, modelId, loopbackPort) {
  const existing = getModel(provider, modelId);
  if (existing) {
    let basePath = defaultBasePathForProvider(provider);
    if (existing.baseUrl) {
      try {
        const parsed = new URL(existing.baseUrl);
        basePath = parsed.pathname.replace(/\/$/, "");
      } catch {
        // fall back to provider default
      }
    }
    return {
      ...existing,
      baseUrl: `http://127.0.0.1:${loopbackPort}${basePath}`,
    };
  }
  const basePath = defaultBasePathForProvider(provider);
  return {
    id: modelId,
    name: modelId,
    api: defaultApiForProvider(provider),
    provider,
    baseUrl: `http://127.0.0.1:${loopbackPort}${basePath}`,
    reasoning: false,
    input: ["text"],
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    contextWindow: 128000,
    maxTokens: 8192,
  };
}

async function main() {
  const { server, port } = await startLoopbackGatewayBridge();
  sendFrame({ type: "ready" });

  const start = await startTurnPromise;
  const model = buildModelForAttempt(start.provider, start.model, port);
  const modelRuntime = await ModelRuntime.create({
    authPath: "/tmp/jailed-pi-auth.json",
    modelsPath: "/tmp/jailed-pi-models.json",
  });
  await modelRuntime.setRuntimeApiKey(
    start.provider,
    "jailed-proxy-placeholder",
  );

  const settingsManager = SettingsManager.inMemory({
    compaction: { enabled: false },
    retry: { enabled: false, maxRetries: 0 },
  });

  const sessionManager = SessionManager.inMemory("/tmp");
  if (Array.isArray(start.history)) {
    for (const entry of start.history) {
      if (entry.role === "user") {
        sessionManager.appendMessage({
          role: "user",
          content: String(entry.content ?? ""),
          timestamp: Number(entry.timestamp || Date.now()),
        });
      } else if (entry.role === "assistant") {
        sessionManager.appendMessage({
          role: "assistant",
          content: [{ type: "text", text: String(entry.content ?? "") }],
          api: model.api,
          provider: model.provider,
          model: model.id,
          usage: {
            input: 0,
            output: 0,
            cacheRead: 0,
            cacheWrite: 0,
            totalTokens: 0,
            cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
          },
          stopReason: "stop",
          timestamp: Number(entry.timestamp || Date.now()),
        });
      }
    }
  }

  const commandProxyTool = {
    name: "command_proxy",
    label: "Command Proxy",
    description:
      start.tool_description ||
      "Invoke an allowlisted guest command through the company guest command proxy.",
    parameters: {
      type: "object",
      additionalProperties: false,
      required: ["kind", "target"],
      properties: {
        kind: {
          type: "string",
          enum: ["docs", "mcp", "cli"],
          description: "Tool family: docs, mcp, or cli.",
        },
        target: {
          type: "string",
          description:
            "For docs: `index` or `get`. For mcp: `<server>/<tool>`. For cli: declared CLI tool slug.",
        },
        arguments: {
          type: "object",
          description: "Structured arguments for the allowlisted command.",
        },
      },
    },
    async execute(_toolCallId, params) {
      const id = nextRequestId++;
      const response = await new Promise((resolve) => {
        pendingTools.set(id, { resolve });
        sendFrame({
          type: "tool_call",
          id,
          kind: params?.kind ?? "",
          target: params?.target ?? "",
          arguments: params?.arguments ?? {},
        });
      });
      if (!response.ok) {
        throw new Error(response.output || "command refused by guest proxy");
      }
      return {
        content: [{ type: "text", text: String(response.output ?? "") }],
        details: { ok: true },
      };
    },
  };

  const resourceLoader = {
    getExtensions: () => ({
      extensions: [],
      errors: [],
      runtime: createExtensionRuntime(),
    }),
    getSkills: () => ({ skills: [], diagnostics: [] }),
    getPrompts: () => ({ prompts: [], diagnostics: [] }),
    getThemes: () => ({ themes: [], diagnostics: [] }),
    getAgentsFiles: () => ({ agentsFiles: [] }),
    getSystemPrompt: () => String(start.system_prompt || ""),
    getSystemPromptSource: () => undefined,
    getAppendSystemPrompt: () => [],
    getAppendSystemPromptSources: () => [],
    extendResources: () => {},
    reload: async () => {},
  };

  const { session } = await createAgentSession({
    cwd: "/tmp",
    agentDir: "/tmp/jailed-pi-agent",
    model,
    thinkingLevel: "off",
    modelRuntime,
    resourceLoader,
    noTools: "builtin",
    tools: ["command_proxy"],
    customTools: [commandProxyTool],
    sessionManager,
    settingsManager,
  });

  try {
    const activeTools = session.getActiveToolNames();
    if (activeTools.length !== 1 || activeTools[0] !== "command_proxy") {
      throw new Error(
        `jail tool invariant violated: expected [command_proxy], got [${activeTools.join(", ")}]`,
      );
    }
    sendFrame({ type: "tools_verified", tools: activeTools });

    session.subscribe((event) => {
      if (
        event.type === "message_update" &&
        event.assistantMessageEvent &&
        event.assistantMessageEvent.type === "text_delta" &&
        typeof event.assistantMessageEvent.delta === "string"
      ) {
        sendFrame({
          type: "text_delta",
          delta: event.assistantMessageEvent.delta,
        });
      }
    });

    await session.prompt(String(start.input ?? ""));
    const messages = session.messages || [];
    const lastAssistant = [...messages]
      .reverse()
      .find((m) => m && m.role === "assistant");
    if (
      lastAssistant &&
      (lastAssistant.stopReason === "error" || lastAssistant.errorMessage)
    ) {
      throw new Error(
        String(lastAssistant.errorMessage || "provider returned error"),
      );
    }
    const finalText = session.getLastAssistantText() ?? "";
    sendFrame({ type: "turn_done", text: finalText });
  } finally {
    session.dispose();
    server.close();
  }
}

main().catch((err) => {
  sendFrame({
    type: "turn_error",
    message: err?.message ? String(err.message) : String(err),
  });
  process.exitCode = 1;
});
