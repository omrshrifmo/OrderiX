import type { Product } from './types';

/**
 * Product display name for the active UI locale: Arabic UI prefers the
 * merchant-entered Arabic name, falling back to the primary name.
 */
export function displayProductName(
  product: Pick<Product, 'name' | 'name_ar'>,
  language: string | null | undefined,
): string {
  if (language === 'ar' && product.name_ar && product.name_ar.trim()) {
    return product.name_ar;
  }
  return product.name;
}
