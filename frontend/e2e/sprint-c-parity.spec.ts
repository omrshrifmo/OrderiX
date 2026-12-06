import { expect, test } from '@playwright/test';
import { E2E_BASE_URL, E2E_SERVER_APP_BASE_URL } from './helpers/urls';

test.describe('Sprint C Turnkey Hospitality & Kiosk Parity', () => {
  test('kiosk route on :3003 renders locked self-ordering kiosk and preset toggle', async ({ page }) => {
    await page.goto(`${E2E_SERVER_APP_BASE_URL}/kiosk`);
    await expect(page.locator('body')).toContainText('Turnkey Kiosk');
    await expect(page.getByText('Your Kiosk Order')).toBeVisible();
  });

  test('pay-at-table route on :3003 renders QR Pay-at-Table view', async ({ page }) => {
    await page.goto(`${E2E_SERVER_APP_BASE_URL}/pay-at-table?table=T1`);
    await expect(page.getByRole('heading', { name: 'QR Pay-at-Table' })).toBeVisible();
  });

  test('call-center route is exported and loads', async ({ page }) => {
    const res = await page.goto(`${E2E_BASE_URL}/call-center`);
    expect(res?.status()).toBeLessThan(400);
  });
});
