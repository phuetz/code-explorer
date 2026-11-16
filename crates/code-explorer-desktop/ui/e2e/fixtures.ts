import { test as base, expect } from "@playwright/test";

// The product opens Chat by default. These suites exercise the Explorer
// welcome screen using explicit fixture state, never a production mock repo.
export const test = base.extend({
  page: async ({ page }, providePage) => {
    await page.addInitScript(() => {
      if (!localStorage.getItem("code-explorer-app-state")) {
        localStorage.setItem("code-explorer-app-state", JSON.stringify({
          state: { mode: "explorer", activeRepo: null, theme: "dark" }, version: 0,
        }));
      }
    });
    await providePage(page);
  },
});
export { expect };
