import { expect, test } from "./fixtures";

test("generation displays a Rust string error from a missing sidecar", async ({ page }) => {
  await page.addInitScript(() => {
    Object.assign(window, { __CE_E2E_ERRORS__: { generate_docs: "Code Explorer CLI binary not found" } });
  });
  await page.goto("/");
  await page.getByRole("button", { name: /code-explorer/i }).click();
  await page.getByRole("button", { name: /manage/i }).click();
  await page.getByRole("tab", { name: /documentation/i }).click();
  await page.getByRole("button", { name: /Generate Docs/i }).click();
  await expect(page.getByRole("alert")).toContainText("Code Explorer CLI binary not found");
});
