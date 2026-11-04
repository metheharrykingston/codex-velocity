// Browser path: same real report, but rendered through a browser DOM.
export default async function run(page, _inputs) {
  await page.locator("#fetch-report").click();
  const display = page.locator("#summary");
  await display.waitFor({ state: "visible" });
  await page.waitForFunction(() => {
    const text = document.querySelector("#summary")?.textContent ?? "";
    return text.startsWith("{");
  }, null, { timeout: 12000 });
  const data = JSON.parse(await display.textContent());
  return { batch_id: data.batch_id, orders: data.orders, net_cents: data.net_cents };
}
