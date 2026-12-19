// Run inside a disposable copy of the OpenIDEA frontend via tests/dock.sh.
import { readFileSync } from "node:fs";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { setContext } from "@/platform/context";
import { ContributedToolbar } from "@/workbench/ContributedToolbar";
import { useContributions, provideToolWindowService } from "@/workbench/contributions";
import { ToolWindowStripe } from "@/workbench/toolwindows/ToolWindows";
import { slotOfId, useToolWindowLayout } from "@/workbench/toolwindows/store";
import { createMemoryPluginsBackend, setPluginsBackend } from "@/features/plugins/backend";
import { clearUiContributions, syncUiContributions } from "@/features/plugins/projection";
import { defineBuiltinUiPoints } from "@/features/plugins/points";
import { usePlugins } from "@/features/plugins/store";
import { revealWindowView } from "@/features/plugins/views/viewWindows";
import { setViewBadge } from "@/features/plugins/views/viewStore";

it("keeps a single dock and marks the profiler without mislabeling a separate Run console", async () => {
  const root = process.env.GO_PROFILER_ROOT!;
  const manifest = JSON.parse(readFileSync("profiler-test.json", "utf8"));
  const pluginId = manifest.id;
  const stop = defineBuiltinUiPoints();
  const show = vi.fn();
  provideToolWindowService({ show } as never);
  const items = ["commands", "views", "menus"].flatMap((point) =>
    manifest.contributes[point].map((decl: { id?: string }, i: number) => ({
      decl,
      pluginId,
      point,
      key: decl.id ?? String(i),
    })),
  );
  const plugins = [
    { ...manifest, enabled: true, status: "active", capabilities: [], warnings: [], icon: null },
  ];
  const runArg = JSON.stringify({ kind: "go", configId: "user:service", running: true });
  const runCommand = vi.fn(async (id, command, argument) => {
    expect(id).toEqual(pluginId);
    if (command === "from-console") expect(argument).toBe(runArg);
    else expect(command).toBe("show-running");
    revealWindowView(id, "profiler");
    return null;
  });
  setPluginsBackend({
    ...createMemoryPluginsBackend([]),
    runCommand,
    assets: async (_, prefix) => {
      const file = prefix === "commandIcon/show-running" ? "profiler-running.svg" : "profiler.svg";
      return [[prefix, readFileSync(root + "/" + file, "utf8")]];
    },
  });
  try {
    usePlugins.setState({ plugins, ui: items });
    await act(async () => {
      syncUiContributions(items, plugins);
    });
    const key = "plugin." + pluginId + ".profiler";
    const dock = useContributions.getState().toolWindows.get(key)!;
    expect(slotOfId(key)).toBe("bottom");
    setContext("workspaceContains:go.mod", true);
    render(
      <>
        <ToolWindowStripe
          side="left"
          visible={useToolWindowLayout.getState().visible}
          windows={[dock]}
        />
        <ContributedToolbar slot="mainToolbar" />
        <ContributedToolbar
          slot="runConsole.toolbar"
          whenContext={{ runConfigKind: "go" }}
          defaultArg={runArg}
        />
      </>,
    );
    const gauges = () => screen.getAllByRole("button", { name: /Go Optimization/ });
    const indicator = 'svg circle[fill="#33B66F"]';
    expect(gauges()).toHaveLength(3);
    const original = gauges()[0];
    expect(document.querySelectorAll(indicator)).toHaveLength(0);
    act(() => {
      setContext("plugin." + pluginId + ".running", true);
      setViewBadge(pluginId, "profiler", "●");
    });
    expect(gauges()).toHaveLength(3);
    expect(gauges()[0]).toBe(original);
    if (process.env.PATCHED === "1") {
      expect(screen.getByRole("img", { name: "Running" })).toBeVisible();
    } else {
      expect(original).toHaveTextContent("●");
    }
    expect(gauges()[1].querySelector(indicator)).toBeTruthy();
    expect(gauges()[2].querySelector(indicator)).toBeNull();
    await act(async () => {
      fireEvent.click(gauges()[1]);
    });
    await act(async () => {
      fireEvent.click(gauges()[2]);
    });
    await vi.waitFor(() => expect(show).toHaveBeenCalledTimes(2));
    expect(show).toHaveBeenCalledWith(key, true);
    act(() => setViewBadge(pluginId, "profiler", "REC"));
    expect(original).toHaveTextContent("REC");
    act(() => {
      setContext("plugin." + pluginId + ".running", false);
      setViewBadge(pluginId, "profiler", null);
    });
    expect(gauges()[0]).toBe(original);
    expect(gauges()).toHaveLength(3);
    expect(document.querySelectorAll(indicator)).toHaveLength(0);
    expect(original).not.toHaveTextContent("REC");
  } finally {
    cleanup();
    clearUiContributions();
    stop();
    setPluginsBackend(null);
  }
});
