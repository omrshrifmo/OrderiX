import { getCountryCallingCode, type CountryCode } from 'libphonenumber-js';
import { isSyntacticallyValidCurrencyCode } from '../shared/print/currency';
import { toWesternDigits, normalizeNumericInput, parseWesternNumber, enforceLatnLocale } from '../shared/digits';

export { toWesternDigits, normalizeNumericInput, parseWesternNumber, enforceLatnLocale };

export interface TaxIdFormat {
  // JS RegExp source (no slashes/flags) — validated case-insensitively.
  pattern: string;
  description: string;
}

// Locale display preferences supported by a country's profile.
export interface CountryLocaleOptions {
  currencyDisplay?: ('rial' | 'toman' | 'toman_short')[];
  digits?: ('locale' | 'latin')[];
  calendar?: ('locale' | 'persian' | 'gregorian')[];
}

export interface Country {
  code: string;
  name: string;
  currency: string;
  timezone: string;
  dialCode: string;
  locale: string;
  taxIdLabel?: string;
  taxName?: string;
  // Format enforced only when an official tax pack is active (undefined = no format enforced).
  taxIdFormat?: TaxIdFormat;
  // Locale display preferences available for this country (undefined = none).
  localeOptions?: CountryLocaleOptions;
}

const dn = new Intl.DisplayNames(['en'], { type: 'region' });

interface Row {
  locale: string;
  currency: string;
  tz: string;
  taxIdLabel?: string;
  taxName?: string;
  taxIdFormat?: TaxIdFormat;
  localeOptions?: CountryLocaleOptions;
}

const SUPPORTED: Record<string, Row> = {
  IN: { locale: 'en-IN', currency: 'INR', tz: 'Asia/Kolkata',                    taxIdLabel: 'GSTIN', taxName: 'GST',
    taxIdFormat: {
      pattern: '^[0-9]{2}[A-Z]{5}[0-9]{4}[A-Z]{1}[1-9A-Z]{1}Z[0-9A-Z]{1}$',
      description: '15 characters: 2-digit state code + 10-character PAN + entity code + "Z" + checksum (e.g. 29ABCDE1234F1Z5)',
    } },
  AR: { locale: 'es-AR', currency: 'ARS', tz: 'America/Argentina/Buenos_Aires',  taxIdLabel: 'CUIT',  taxName: 'IVA' },
  US: { locale: 'en-US', currency: 'USD', tz: 'America/New_York',                taxIdLabel: 'EIN',   taxName: 'Sales Tax' },
  CA: { locale: 'en-CA', currency: 'CAD', tz: 'America/Toronto',                 taxIdLabel: 'BN',    taxName: 'GST/HST' },
  GB: { locale: 'en-GB', currency: 'GBP', tz: 'Europe/London',                   taxIdLabel: 'VAT',   taxName: 'VAT' },
  TH: { locale: 'th-TH', currency: 'THB', tz: 'Asia/Bangkok',                    taxIdLabel: 'Tax ID',taxName: 'VAT' },
  SG: { locale: 'en-SG', currency: 'SGD', tz: 'Asia/Singapore',                  taxIdLabel: 'UEN',   taxName: 'GST' },
  MY: { locale: 'ms-MY', currency: 'MYR', tz: 'Asia/Kuala_Lumpur',                                                     taxName: 'SST' },
  ID: { locale: 'id-ID', currency: 'IDR', tz: 'Asia/Jakarta',                    taxIdLabel: 'NPWP',  taxName: 'VAT' },
  PH: { locale: 'en-PH', currency: 'PHP', tz: 'Asia/Manila',                     taxIdLabel: 'TIN',   taxName: 'VAT' },
  VN: { locale: 'vi-VN', currency: 'VND', tz: 'Asia/Ho_Chi_Minh',                taxIdLabel: 'MST',   taxName: 'VAT' },
  AU: { locale: 'en-AU', currency: 'AUD', tz: 'Australia/Sydney',                taxIdLabel: 'ABN',   taxName: 'GST' },
  NZ: { locale: 'en-NZ', currency: 'NZD', tz: 'Pacific/Auckland',                taxIdLabel: 'IRD',   taxName: 'GST' },
  AE: { locale: 'ar-AE-u-nu-latn', currency: 'AED', tz: 'Asia/Dubai',                      taxIdLabel: 'TRN',   taxName: 'VAT' },
  SA: { locale: 'ar-SA-u-nu-latn', currency: 'SAR', tz: 'Asia/Riyadh',                     taxIdLabel: 'VAT',   taxName: 'VAT' },
  ZA: { locale: 'en-ZA', currency: 'ZAR', tz: 'Africa/Johannesburg',             taxIdLabel: 'VAT',   taxName: 'VAT' },
  MA: { locale: 'fr-MA', currency: 'MAD', tz: 'Africa/Casablanca',               taxIdLabel: 'Tax ID',taxName: 'VAT' },
  KE: { locale: 'en-KE', currency: 'KES', tz: 'Africa/Nairobi',                  taxIdLabel: 'PIN',   taxName: 'VAT' },
  NG: { locale: 'en-NG', currency: 'NGN', tz: 'Africa/Lagos',                    taxIdLabel: 'TIN',   taxName: 'VAT' },
  BR: { locale: 'pt-BR', currency: 'BRL', tz: 'America/Sao_Paulo',               taxIdLabel: 'CNPJ',  taxName: 'ICMS' },
  MX: { locale: 'es-MX', currency: 'MXN', tz: 'America/Mexico_City',             taxIdLabel: 'RFC',   taxName: 'IVA' },
  CL: { locale: 'es-CL', currency: 'CLP', tz: 'America/Santiago',                taxIdLabel: 'RUT',   taxName: 'IVA' },
  UY: { locale: 'es-UY', currency: 'UYU', tz: 'America/Montevideo',              taxIdLabel: 'RUT',   taxName: 'IVA' },
  PY: { locale: 'es-PY', currency: 'PYG', tz: 'America/Asuncion',                taxIdLabel: 'RUC',   taxName: 'IVA' },
  JP: { locale: 'ja-JP', currency: 'JPY', tz: 'Asia/Tokyo',                                                            taxName: 'VAT' },
  KR: { locale: 'ko-KR', currency: 'KRW', tz: 'Asia/Seoul',                      taxIdLabel: 'BRN',   taxName: 'VAT' },
  CN: { locale: 'zh-CN', currency: 'CNY', tz: 'Asia/Shanghai',                   taxIdLabel: 'USCC',  taxName: 'VAT' },
  HK: { locale: 'zh-HK', currency: 'HKD', tz: 'Asia/Hong_Kong' },
  TW: { locale: 'zh-TW', currency: 'TWD', tz: 'Asia/Taipei',                     taxIdLabel: 'UBN',   taxName: 'VAT' },
  PK: { locale: 'en-PK', currency: 'PKR', tz: 'Asia/Karachi',                    taxIdLabel: 'NTN',   taxName: 'GST' },
  BD: { locale: 'bn-BD', currency: 'BDT', tz: 'Asia/Dhaka',                      taxIdLabel: 'TIN',   taxName: 'VAT' },
  LK: { locale: 'en-LK', currency: 'LKR', tz: 'Asia/Colombo',                    taxIdLabel: 'TIN',   taxName: 'VAT' },
  NP: { locale: 'ne-NP', currency: 'NPR', tz: 'Asia/Kathmandu',                  taxIdLabel: 'TIN',   taxName: 'VAT' },
  EG: { locale: 'ar-EG-u-nu-latn', currency: 'EGP', tz: 'Africa/Cairo',                    taxIdLabel: 'TIN',   taxName: 'VAT' },
  IL: { locale: 'he-IL', currency: 'ILS', tz: 'Asia/Jerusalem',                                                      taxName: 'VAT' },
  TR: { locale: 'tr-TR', currency: 'TRY', tz: 'Europe/Istanbul',                 taxIdLabel: 'VKN',   taxName: 'KDV' },
  IR: { locale: 'fa-IR', currency: 'IRR', tz: 'Asia/Tehran',                     taxIdLabel: 'Economic Code', taxName: 'VAT',
    localeOptions: {
      currencyDisplay: ['rial', 'toman', 'toman_short'],
      digits: ['locale', 'latin'],
      calendar: ['locale', 'persian', 'gregorian'],
    } },

  // Eurozone
  DE: { locale: 'de-DE', currency: 'EUR', tz: 'Europe/Berlin', taxIdLabel: 'Steuernummer' },
  FR: { locale: 'fr-FR', currency: 'EUR', tz: 'Europe/Paris' },
  IT: { locale: 'it-IT', currency: 'EUR', tz: 'Europe/Rome' },
  ES: { locale: 'es-ES', currency: 'EUR', tz: 'Europe/Madrid' },
  PT: { locale: 'pt-PT', currency: 'EUR', tz: 'Europe/Lisbon' },
  NL: { locale: 'nl-NL', currency: 'EUR', tz: 'Europe/Amsterdam' },
  BE: { locale: 'nl-BE', currency: 'EUR', tz: 'Europe/Brussels' },
  IE: { locale: 'en-IE', currency: 'EUR', tz: 'Europe/Dublin' },
  AT: { locale: 'de-AT', currency: 'EUR', tz: 'Europe/Vienna' },
  GR: { locale: 'el-GR', currency: 'EUR', tz: 'Europe/Athens' },
  FI: { locale: 'fi-FI', currency: 'EUR', tz: 'Europe/Helsinki' },
  LU: { locale: 'fr-LU', currency: 'EUR', tz: 'Europe/Luxembourg' },
  MT: { locale: 'en-MT', currency: 'EUR', tz: 'Europe/Malta' },
  CY: { locale: 'el-CY', currency: 'EUR', tz: 'Asia/Nicosia' },
  SK: { locale: 'sk-SK', currency: 'EUR', tz: 'Europe/Bratislava' },
  SI: { locale: 'sl-SI', currency: 'EUR', tz: 'Europe/Ljubljana' },
  EE: { locale: 'et-EE', currency: 'EUR', tz: 'Europe/Tallinn' },
  LV: { locale: 'lv-LV', currency: 'EUR', tz: 'Europe/Riga' },
  LT: { locale: 'lt-LT', currency: 'EUR', tz: 'Europe/Vilnius' },
  HR: { locale: 'hr-HR', currency: 'EUR', tz: 'Europe/Zagreb' },

  // Europe (non-euro)
  CH: { locale: 'de-CH', currency: 'CHF', tz: 'Europe/Zurich' },
  SE: { locale: 'sv-SE', currency: 'SEK', tz: 'Europe/Stockholm' },
  NO: { locale: 'nb-NO', currency: 'NOK', tz: 'Europe/Oslo' },
  DK: { locale: 'da-DK', currency: 'DKK', tz: 'Europe/Copenhagen' },
  PL: { locale: 'pl-PL', currency: 'PLN', tz: 'Europe/Warsaw' },
  CZ: { locale: 'cs-CZ', currency: 'CZK', tz: 'Europe/Prague' },
  HU: { locale: 'hu-HU', currency: 'HUF', tz: 'Europe/Budapest' },
  RO: { locale: 'ro-RO', currency: 'RON', tz: 'Europe/Bucharest' },
  BG: { locale: 'bg-BG', currency: 'BGN', tz: 'Europe/Sofia' },
  IS: { locale: 'is-IS', currency: 'ISK', tz: 'Atlantic/Reykjavik' },
  RS: { locale: 'sr-RS', currency: 'RSD', tz: 'Europe/Belgrade' },
  UA: { locale: 'uk-UA', currency: 'UAH', tz: 'Europe/Kyiv' },
  AL: { locale: 'sq-AL', currency: 'ALL', tz: 'Europe/Tirane' },
  MK: { locale: 'mk-MK', currency: 'MKD', tz: 'Europe/Skopje' },
  BA: { locale: 'bs-BA', currency: 'BAM', tz: 'Europe/Sarajevo' },
  MD: { locale: 'ro-MD', currency: 'MDL', tz: 'Europe/Chisinau' },
  GE: { locale: 'ka-GE', currency: 'GEL', tz: 'Asia/Tbilisi' },
  AM: { locale: 'hy-AM', currency: 'AMD', tz: 'Asia/Yerevan' },
  AZ: { locale: 'az-AZ', currency: 'AZN', tz: 'Asia/Baku' },

  // Middle East (GCC & Levant)
  QA: { locale: 'ar-QA-u-nu-latn', currency: 'QAR', tz: 'Asia/Qatar' },
  KW: { locale: 'ar-KW-u-nu-latn', currency: 'KWD', tz: 'Asia/Kuwait' },
  BH: { locale: 'ar-BH-u-nu-latn', currency: 'BHD', tz: 'Asia/Bahrain' },
  OM: { locale: 'ar-OM-u-nu-latn', currency: 'OMR', tz: 'Asia/Muscat' },
  JO: { locale: 'ar-JO-u-nu-latn', currency: 'JOD', tz: 'Asia/Amman' },
  LB: { locale: 'ar-LB-u-nu-latn', currency: 'LBP', tz: 'Asia/Beirut' },
  IQ: { locale: 'ar-IQ-u-nu-latn', currency: 'IQD', tz: 'Asia/Baghdad' },
  YE: { locale: 'ar-YE-u-nu-latn', currency: 'YER', tz: 'Asia/Aden' },

  // Africa
  GH: { locale: 'en-GH', currency: 'GHS', tz: 'Africa/Accra' },
  TZ: { locale: 'en-TZ', currency: 'TZS', tz: 'Africa/Dar_es_Salaam' },
  UG: { locale: 'en-UG', currency: 'UGX', tz: 'Africa/Kampala' },
  ET: { locale: 'am-ET', currency: 'ETB', tz: 'Africa/Addis_Ababa' },
  RW: { locale: 'en-RW', currency: 'RWF', tz: 'Africa/Kigali' },
  CI: { locale: 'fr-CI', currency: 'XOF', tz: 'Africa/Abidjan' },
  SN: { locale: 'fr-SN', currency: 'XOF', tz: 'Africa/Dakar' },
  CM: { locale: 'fr-CM', currency: 'XAF', tz: 'Africa/Douala' },
  ZM: { locale: 'en-ZM', currency: 'ZMW', tz: 'Africa/Lusaka' },
  MU: { locale: 'en-MU', currency: 'MUR', tz: 'Indian/Mauritius' },
  TN: { locale: 'ar-TN-u-nu-latn', currency: 'TND', tz: 'Africa/Tunis' },
  DZ: { locale: 'ar-DZ-u-nu-latn', currency: 'DZD', tz: 'Africa/Algiers' },
  BW: { locale: 'en-BW', currency: 'BWP', tz: 'Africa/Gaborone' },
  NA: { locale: 'en-NA', currency: 'NAD', tz: 'Africa/Windhoek' },
  MZ: { locale: 'pt-MZ', currency: 'MZN', tz: 'Africa/Maputo' },
  AO: { locale: 'pt-AO', currency: 'AOA', tz: 'Africa/Luanda' },

  // Asia (remaining)
  KZ: { locale: 'kk-KZ', currency: 'KZT', tz: 'Asia/Almaty' },
  UZ: { locale: 'uz-UZ', currency: 'UZS', tz: 'Asia/Tashkent' },
  MN: { locale: 'mn-MN', currency: 'MNT', tz: 'Asia/Ulaanbaatar' },
  MM: { locale: 'my-MM', currency: 'MMK', tz: 'Asia/Yangon' },
  KH: { locale: 'km-KH', currency: 'KHR', tz: 'Asia/Phnom_Penh' },
  LA: { locale: 'lo-LA', currency: 'LAK', tz: 'Asia/Vientiane' },
  BN: { locale: 'ms-BN', currency: 'BND', tz: 'Asia/Brunei' },
  MO: { locale: 'zh-MO', currency: 'MOP', tz: 'Asia/Macau' },
  MV: { locale: 'dv-MV', currency: 'MVR', tz: 'Indian/Maldives' },
  BT: { locale: 'dz-BT', currency: 'BTN', tz: 'Asia/Thimphu' },
  AF: { locale: 'fa-AF', currency: 'AFN', tz: 'Asia/Kabul' },

  // Americas (remaining)
  GT: { locale: 'es-GT', currency: 'GTQ', tz: 'America/Guatemala' },
  CR: { locale: 'es-CR', currency: 'CRC', tz: 'America/Costa_Rica' },
  PA: { locale: 'es-PA', currency: 'PAB', tz: 'America/Panama' },
  DO: { locale: 'es-DO', currency: 'DOP', tz: 'America/Santo_Domingo' },
  HN: { locale: 'es-HN', currency: 'HNL', tz: 'America/Tegucigalpa' },
  SV: { locale: 'es-SV', currency: 'USD', tz: 'America/El_Salvador' },
  NI: { locale: 'es-NI', currency: 'NIO', tz: 'America/Managua' },
  BZ: { locale: 'en-BZ', currency: 'BZD', tz: 'America/Belize' },
  JM: { locale: 'en-JM', currency: 'JMD', tz: 'America/Jamaica' },
  TT: { locale: 'en-TT', currency: 'TTD', tz: 'America/Port_of_Spain' },
  BS: { locale: 'en-BS', currency: 'BSD', tz: 'America/Nassau' },
  BB: { locale: 'en-BB', currency: 'BBD', tz: 'America/Barbados' },
  HT: { locale: 'fr-HT', currency: 'HTG', tz: 'America/Port-au-Prince' },
  BO: { locale: 'es-BO', currency: 'BOB', tz: 'America/La_Paz' },
  EC: { locale: 'es-EC', currency: 'USD', tz: 'America/Guayaquil' },
  CO: { locale: 'es-CO', currency: 'COP', tz: 'America/Bogota' },
  PE: { locale: 'es-PE', currency: 'PEN', tz: 'America/Lima' },
  VE: { locale: 'es-VE', currency: 'VES', tz: 'America/Caracas' },

  // Oceania (remaining)
  FJ: { locale: 'en-FJ', currency: 'FJD', tz: 'Pacific/Fiji' },
  PG: { locale: 'en-PG', currency: 'PGK', tz: 'Pacific/Port_Moresby' },

  // Remaining ISO-3166 countries & territories
  AC: { locale: 'en-SH', currency: 'SHP', tz: 'Atlantic/St_Helena' },
  AD: { locale: 'ca-AD', currency: 'EUR', tz: 'Europe/Andorra', taxIdLabel: 'NRT', taxName: 'IGI' },
  AG: { locale: 'en-AG', currency: 'XCD', tz: 'America/Antigua', taxIdLabel: 'TIN', taxName: 'ABST' },
  AI: { locale: 'en-AI', currency: 'XCD', tz: 'America/Anguilla' },
  AS: { locale: 'en-AS', currency: 'USD', tz: 'Pacific/Pago_Pago' },
  AW: { locale: 'nl-AW', currency: 'AWG', tz: 'America/Aruba', taxIdLabel: 'TIN', taxName: 'BBO' },
  AX: { locale: 'sv-AX', currency: 'EUR', tz: 'Europe/Mariehamn', taxIdLabel: 'VAT', taxName: 'ALV' },
  BF: { locale: 'fr-BF', currency: 'XOF', tz: 'Africa/Ouagadougou', taxIdLabel: 'IFU', taxName: 'TVA' },
  BI: { locale: 'fr-BI', currency: 'BIF', tz: 'Africa/Bujumbura', taxIdLabel: 'NIF', taxName: 'TVA' },
  BJ: { locale: 'fr-BJ', currency: 'XOF', tz: 'Africa/Porto-Novo', taxIdLabel: 'IFU', taxName: 'TVA' },
  BL: { locale: 'fr-BL', currency: 'EUR', tz: 'America/St_Barthelemy' },
  BM: { locale: 'en-BM', currency: 'BMD', tz: 'Atlantic/Bermuda' },
  BQ: { locale: 'nl-BQ', currency: 'USD', tz: 'America/Kralendijk', taxIdLabel: 'CRIB', taxName: 'ABB' },
  BY: { locale: 'ru-BY', currency: 'BYN', tz: 'Europe/Minsk', taxIdLabel: 'UNP', taxName: 'VAT' },
  CC: { locale: 'en-CC', currency: 'AUD', tz: 'Indian/Cocos', taxIdLabel: 'ABN', taxName: 'GST' },
  CD: { locale: 'fr-CD', currency: 'CDF', tz: 'Africa/Kinshasa', taxIdLabel: 'NIF', taxName: 'TVA' },
  CF: { locale: 'fr-CF', currency: 'XAF', tz: 'Africa/Bangui', taxIdLabel: 'NIF', taxName: 'TVA' },
  CG: { locale: 'fr-CG', currency: 'XAF', tz: 'Africa/Brazzaville', taxIdLabel: 'NIU', taxName: 'TVA' },
  CK: { locale: 'en-CK', currency: 'NZD', tz: 'Pacific/Rarotonga', taxIdLabel: 'TIN', taxName: 'VAT' },
  CU: { locale: 'es-CU', currency: 'CUP', tz: 'America/Havana', taxIdLabel: 'NIT', taxName: 'Impuesto' },
  CV: { locale: 'pt-CV', currency: 'CVE', tz: 'Atlantic/Cape_Verde', taxIdLabel: 'NIF', taxName: 'IVA' },
  CW: { locale: 'nl-CW', currency: 'ANG', tz: 'America/Curacao', taxIdLabel: 'CRIB', taxName: 'OB' },
  CX: { locale: 'en-CX', currency: 'AUD', tz: 'Indian/Christmas', taxIdLabel: 'ABN', taxName: 'GST' },
  DJ: { locale: 'fr-DJ', currency: 'DJF', tz: 'Africa/Djibouti', taxIdLabel: 'NIF', taxName: 'TVA' },
  DM: { locale: 'en-DM', currency: 'XCD', tz: 'America/Dominica', taxIdLabel: 'TIN', taxName: 'VAT' },
  EH: { locale: 'ar-EH-u-nu-latn', currency: 'MAD', tz: 'Africa/El_Aaiun' },
  ER: { locale: 'ti-ER', currency: 'ERN', tz: 'Africa/Asmara', taxIdLabel: 'TIN', taxName: 'Sales Tax' },
  FK: { locale: 'en-FK', currency: 'FKP', tz: 'Atlantic/Stanley' },
  FM: { locale: 'en-FM', currency: 'USD', tz: 'Pacific/Pohnpei' },
  FO: { locale: 'fo-FO', currency: 'DKK', tz: 'Atlantic/Faroe', taxIdLabel: 'V-tal', taxName: 'MVG' },
  GA: { locale: 'fr-GA', currency: 'XAF', tz: 'Africa/Libreville', taxIdLabel: 'NIF', taxName: 'TVA' },
  GD: { locale: 'en-GD', currency: 'XCD', tz: 'America/Grenada', taxIdLabel: 'TIN', taxName: 'VAT' },
  GF: { locale: 'fr-GF', currency: 'EUR', tz: 'America/Cayenne', taxIdLabel: 'SIRET', taxName: 'TVA' },
  GG: { locale: 'en-GG', currency: 'GBP', tz: 'Europe/Guernsey' },
  GI: { locale: 'en-GI', currency: 'GIP', tz: 'Europe/Gibraltar' },
  GL: { locale: 'kl-GL', currency: 'DKK', tz: 'America/Nuuk', taxIdLabel: 'CVR' },
  GM: { locale: 'en-GM', currency: 'GMD', tz: 'Africa/Banjul', taxIdLabel: 'TIN', taxName: 'VAT' },
  GN: { locale: 'fr-GN', currency: 'GNF', tz: 'Africa/Conakry', taxIdLabel: 'NIF', taxName: 'TVA' },
  GP: { locale: 'fr-GP', currency: 'EUR', tz: 'America/Guadeloupe', taxIdLabel: 'SIRET', taxName: 'TVA' },
  GQ: { locale: 'es-GQ', currency: 'XAF', tz: 'Africa/Malabo', taxIdLabel: 'NIF', taxName: 'IVA' },
  GU: { locale: 'en-GU', currency: 'USD', tz: 'Pacific/Guam', taxIdLabel: 'EIN', taxName: 'GRT' },
  GW: { locale: 'pt-GW', currency: 'XOF', tz: 'Africa/Bissau', taxIdLabel: 'NIF', taxName: 'IVA' },
  GY: { locale: 'en-GY', currency: 'GYD', tz: 'America/Guyana', taxIdLabel: 'TIN', taxName: 'VAT' },
  IM: { locale: 'en-IM', currency: 'GBP', tz: 'Europe/Isle_of_Man', taxIdLabel: 'VAT', taxName: 'VAT' },
  IO: { locale: 'en-IO', currency: 'USD', tz: 'Indian/Chagos' },
  JE: { locale: 'en-JE', currency: 'GBP', tz: 'Europe/Jersey', taxIdLabel: 'GST', taxName: 'GST' },
  KG: { locale: 'ky-KG', currency: 'KGS', tz: 'Asia/Bishkek', taxIdLabel: 'INN', taxName: 'VAT' },
  KI: { locale: 'en-KI', currency: 'AUD', tz: 'Pacific/Tarawa', taxIdLabel: 'TIN', taxName: 'VAT' },
  KM: { locale: 'fr-KM', currency: 'KMF', tz: 'Indian/Comoro' },
  KN: { locale: 'en-KN', currency: 'XCD', tz: 'America/St_Kitts', taxIdLabel: 'TIN', taxName: 'VAT' },
  KP: { locale: 'ko-KP', currency: 'KPW', tz: 'Asia/Pyongyang' },
  KY: { locale: 'en-KY', currency: 'KYD', tz: 'America/Cayman' },
  LC: { locale: 'en-LC', currency: 'XCD', tz: 'America/St_Lucia', taxIdLabel: 'TIN', taxName: 'VAT' },
  LI: { locale: 'de-LI', currency: 'CHF', tz: 'Europe/Vaduz', taxIdLabel: 'UID', taxName: 'MWST' },
  LR: { locale: 'en-LR', currency: 'LRD', tz: 'Africa/Monrovia', taxIdLabel: 'TIN', taxName: 'GST' },
  LS: { locale: 'en-LS', currency: 'LSL', tz: 'Africa/Maseru', taxIdLabel: 'TIN', taxName: 'VAT' },
  LY: { locale: 'ar-LY-u-nu-latn', currency: 'LYD', tz: 'Africa/Tripoli', taxIdLabel: 'TIN' },
  MC: { locale: 'fr-MC', currency: 'EUR', tz: 'Europe/Monaco', taxIdLabel: 'TVA', taxName: 'TVA' },
  ME: { locale: 'sr-ME', currency: 'EUR', tz: 'Europe/Podgorica', taxIdLabel: 'PIB', taxName: 'PDV' },
  MF: { locale: 'fr-MF', currency: 'EUR', tz: 'America/Marigot', taxIdLabel: 'SIRET', taxName: 'TGCA' },
  MG: { locale: 'fr-MG', currency: 'MGA', tz: 'Indian/Antananarivo', taxIdLabel: 'NIF', taxName: 'TVA' },
  MH: { locale: 'en-MH', currency: 'USD', tz: 'Pacific/Majuro' },
  ML: { locale: 'fr-ML', currency: 'XOF', tz: 'Africa/Bamako', taxIdLabel: 'NIF', taxName: 'TVA' },
  MP: { locale: 'en-MP', currency: 'USD', tz: 'Pacific/Saipan' },
  MQ: { locale: 'fr-MQ', currency: 'EUR', tz: 'America/Martinique', taxIdLabel: 'SIRET', taxName: 'TVA' },
  MR: { locale: 'ar-MR-u-nu-latn', currency: 'MRU', tz: 'Africa/Nouakchott', taxIdLabel: 'NIF', taxName: 'TVA' },
  MS: { locale: 'en-MS', currency: 'XCD', tz: 'America/Montserrat' },
  MW: { locale: 'en-MW', currency: 'MWK', tz: 'Africa/Blantyre', taxIdLabel: 'TPIN', taxName: 'VAT' },
  NC: { locale: 'fr-NC', currency: 'XPF', tz: 'Pacific/Noumea', taxIdLabel: 'RIDET', taxName: 'TGC' },
  NE: { locale: 'fr-NE', currency: 'XOF', tz: 'Africa/Niamey', taxIdLabel: 'NIF', taxName: 'TVA' },
  NF: { locale: 'en-NF', currency: 'AUD', tz: 'Pacific/Norfolk' },
  NR: { locale: 'en-NR', currency: 'AUD', tz: 'Pacific/Nauru' },
  NU: { locale: 'en-NU', currency: 'NZD', tz: 'Pacific/Niue', taxName: 'NCT' },
  PF: { locale: 'fr-PF', currency: 'XPF', tz: 'Pacific/Tahiti', taxIdLabel: 'TAHITI', taxName: 'TVA' },
  PM: { locale: 'fr-PM', currency: 'EUR', tz: 'America/Miquelon' },
  PR: { locale: 'es-PR', currency: 'USD', tz: 'America/Puerto_Rico', taxIdLabel: 'EIN', taxName: 'IVU' },
  PS: { locale: 'ar-PS-u-nu-latn', currency: 'ILS', tz: 'Asia/Hebron', taxIdLabel: 'TIN', taxName: 'VAT' },
  PW: { locale: 'en-PW', currency: 'USD', tz: 'Pacific/Palau', taxName: 'PGST' },
  RE: { locale: 'fr-RE', currency: 'EUR', tz: 'Indian/Reunion', taxIdLabel: 'SIRET', taxName: 'TVA' },
  RU: { locale: 'ru-RU', currency: 'RUB', tz: 'Europe/Moscow', taxIdLabel: 'INN', taxName: 'VAT' },
  SB: { locale: 'en-SB', currency: 'SBD', tz: 'Pacific/Guadalcanal', taxIdLabel: 'TIN', taxName: 'Sales Tax' },
  SC: { locale: 'en-SC', currency: 'SCR', tz: 'Indian/Mahe', taxIdLabel: 'TIN', taxName: 'VAT' },
  SD: { locale: 'ar-SD-u-nu-latn', currency: 'SDG', tz: 'Africa/Khartoum', taxIdLabel: 'TIN', taxName: 'VAT' },
  SH: { locale: 'en-SH', currency: 'SHP', tz: 'Atlantic/St_Helena' },
  SJ: { locale: 'nb-SJ', currency: 'NOK', tz: 'Arctic/Longyearbyen' },
  SL: { locale: 'en-SL', currency: 'SLE', tz: 'Africa/Freetown', taxIdLabel: 'TIN', taxName: 'GST' },
  SM: { locale: 'it-SM', currency: 'EUR', tz: 'Europe/San_Marino', taxIdLabel: 'COE', taxName: 'Monofase' },
  SO: { locale: 'so-SO', currency: 'SOS', tz: 'Africa/Mogadishu', taxIdLabel: 'TIN', taxName: 'Sales Tax' },
  SR: { locale: 'nl-SR', currency: 'SRD', tz: 'America/Paramaribo', taxIdLabel: 'FIN', taxName: 'BTW' },
  SS: { locale: 'en-SS', currency: 'SSP', tz: 'Africa/Juba', taxIdLabel: 'TIN', taxName: 'Sales Tax' },
  ST: { locale: 'pt-ST', currency: 'STN', tz: 'Africa/Sao_Tome', taxIdLabel: 'NIF', taxName: 'IVA' },
  SX: { locale: 'nl-SX', currency: 'ANG', tz: 'America/Lower_Princes', taxIdLabel: 'CRIB', taxName: 'TOT' },
  SY: { locale: 'ar-SY-u-nu-latn', currency: 'SYP', tz: 'Asia/Damascus', taxIdLabel: 'TIN' },
  SZ: { locale: 'en-SZ', currency: 'SZL', tz: 'Africa/Mbabane', taxIdLabel: 'TIN', taxName: 'VAT' },
  TA: { locale: 'en-SH', currency: 'GBP', tz: 'Atlantic/St_Helena' },
  TC: { locale: 'en-TC', currency: 'USD', tz: 'America/Grand_Turk' },
  TD: { locale: 'fr-TD', currency: 'XAF', tz: 'Africa/Ndjamena', taxIdLabel: 'NIF', taxName: 'TVA' },
  TG: { locale: 'fr-TG', currency: 'XOF', tz: 'Africa/Lome', taxIdLabel: 'NIF', taxName: 'TVA' },
  TJ: { locale: 'tg-TJ', currency: 'TJS', tz: 'Asia/Dushanbe', taxIdLabel: 'INN', taxName: 'VAT' },
  TK: { locale: 'en-TK', currency: 'NZD', tz: 'Pacific/Fakaofo' },
  TL: { locale: 'pt-TL', currency: 'USD', tz: 'Asia/Dili', taxIdLabel: 'TIN', taxName: 'Sales Tax' },
  TM: { locale: 'tk-TM', currency: 'TMT', tz: 'Asia/Ashgabat', taxIdLabel: 'TIN', taxName: 'VAT' },
  TO: { locale: 'to-TO', currency: 'TOP', tz: 'Pacific/Tongatapu', taxIdLabel: 'TIN', taxName: 'CT' },
  TV: { locale: 'en-TV', currency: 'AUD', tz: 'Pacific/Funafuti', taxName: 'TCT' },
  VA: { locale: 'it-VA', currency: 'EUR', tz: 'Europe/Vatican' },
  VC: { locale: 'en-VC', currency: 'XCD', tz: 'America/St_Vincent', taxIdLabel: 'TIN', taxName: 'VAT' },
  VG: { locale: 'en-VG', currency: 'USD', tz: 'America/Tortola' },
  VI: { locale: 'en-VI', currency: 'USD', tz: 'America/St_Thomas', taxIdLabel: 'EIN' },
  VU: { locale: 'bi-VU', currency: 'VUV', tz: 'Pacific/Efate', taxIdLabel: 'TIN', taxName: 'VAT' },
  WF: { locale: 'fr-WF', currency: 'XPF', tz: 'Pacific/Wallis' },
  WS: { locale: 'sm-WS', currency: 'WST', tz: 'Pacific/Apia', taxIdLabel: 'TIN', taxName: 'VAGST' },
  XK: { locale: 'sq-XK', currency: 'EUR', tz: 'Europe/Belgrade', taxIdLabel: 'NUI', taxName: 'TVSH' },
  YT: { locale: 'fr-YT', currency: 'EUR', tz: 'Indian/Mayotte', taxIdLabel: 'SIRET', taxName: 'TVA' },
  ZW: { locale: 'en-ZW', currency: 'ZWL', tz: 'Africa/Harare', taxIdLabel: 'TIN', taxName: 'VAT' },
};

function build(code: string): Country {
  const r = SUPPORTED[code];
  return {
    code,
    name: dn.of(code) ?? code,
    currency: r.currency,
    timezone: r.tz,
    dialCode: (() => { try { return `+${getCountryCallingCode(code as CountryCode)}`; } catch { return '+1'; } })(),
    locale: r.locale,
    taxIdLabel: r.taxIdLabel,
    taxName: r.taxName,
    taxIdFormat: r.taxIdFormat,
    localeOptions: r.localeOptions,
  };
}

export const COUNTRIES: Country[] = Object.keys(SUPPORTED)
  .map(build)
  .sort((a, b) => {
    if (a.code === 'IN') return -1;
    if (b.code === 'IN') return 1;
    if (a.code === 'AR') return -1;
    if (b.code === 'AR') return 1;
    return a.name.localeCompare(b.name);
  });

export const getCountryByCode = (code: string): Country | undefined => {
  if (!code) return undefined;
  return COUNTRIES.find((c) => c.code === code.toUpperCase());
};

// countryCode is required: regional settings come from signup, never from a
// fallback (docs/reference/product-invariants.md). Every caller resolves this from an
// already-configured store's settings/tenant, so RegionalNotConfiguredError
// here indicates a real bug upstream, not a state to silently paper over.
export function resolveTenantCurrency(currency: unknown, countryCode: string): string {
  // The country must be real before an explicit currency is ever trusted —
  // otherwise a syntactically-valid-but-bogus currency (e.g. 'ZZZ') masks an
  // unresolvable country and this never throws, silently processing money
  // under invalid regional settings.
  const country = getCountryByCode(countryCode);
  if (!country) throw new RegionalNotConfiguredError(countryCode);
  if (typeof currency === 'string') {
    const normalized = currency.trim().toUpperCase();
    if (isSyntacticallyValidCurrencyCode(normalized)) return normalized;
  }
  return country.currency;
}

// Neutral fallback preferences for locales without country-specific options.
const NEUTRAL_LOCALE_PREFERENCES = {
  currency_display: 'rial',
  number_digits: 'locale',
  calendar: 'locale',
} as const;

export type LocalePreferenceKey = keyof typeof NEUTRAL_LOCALE_PREFERENCES;

const LOCALE_OPTION_FIELDS: Record<LocalePreferenceKey, keyof CountryLocaleOptions> = {
  currency_display: 'currencyDisplay',
  number_digits: 'digits',
  calendar: 'calendar',
};

export function isLocalePreferenceKey(key: string): key is LocalePreferenceKey {
  return key === 'currency_display' || key === 'number_digits' || key === 'calendar';
}

export function isLocalePreferenceSupported(key: LocalePreferenceKey, value: string, countryCode: string): boolean {
  if (value === NEUTRAL_LOCALE_PREFERENCES[key]) return true;
  const options = getCountryByCode(countryCode)?.localeOptions?.[LOCALE_OPTION_FIELDS[key]];
  return Array.isArray(options) && (options as readonly string[]).includes(value);
}

export function resolveStoredLocalePreference(key: LocalePreferenceKey, stored: string | undefined, countryCode: string): string {
  if (stored && isLocalePreferenceSupported(key, stored, countryCode)) return stored;
  return NEUTRAL_LOCALE_PREFERENCES[key];
}

export const getCurrencySymbol = (currency: string, locale = 'en-US'): string => {
  if (!currency) return currency;
  try {
    const symbol = new Intl.NumberFormat(locale, { style: 'currency', currency, currencyDisplay: 'narrowSymbol' })
      .formatToParts(0)
      .find((p) => p.type === 'currency')?.value;
    return symbol && symbol !== '¤' ? symbol : currency;
  } catch {
    return currency;
  }
};

// Iran/Persian display preferences (rendering only; stored amounts remain canonical IRR/Rial).
export type CurrencyDisplay = 'rial' | 'toman' | 'toman_short';
export type DigitMode = 'locale' | 'latin';
export type CalendarMode = 'locale' | 'persian' | 'gregorian';

export interface LocalePreferences {
  currencyDisplay?: CurrencyDisplay;
  digits?: DigitMode;
  calendar?: CalendarMode;
}

const IRAN_CURRENCY = 'IRR';
const TOMAN_PER_RIAL = 10;

const normalizePreferences = (prefs?: LocalePreferences): Required<LocalePreferences> => ({
  currencyDisplay: prefs?.currencyDisplay ?? 'rial',
  digits: prefs?.digits ?? 'locale',
  calendar: prefs?.calendar ?? 'locale',
});

export const formatCurrency = (amount: number, currency: string, locale = 'en-US'): string => {
  if (!currency) return toWesternDigits(amount.toFixed(2));
  const isArabic = locale.startsWith('ar') || locale.includes('-ar');
  const targetLocale = isArabic ? enforceLatnLocale(locale) : locale;
  try {
    const formatted = new Intl.NumberFormat(targetLocale, {
      style: 'currency',
      currency,
      currencyDisplay: 'narrowSymbol',
      ...(isArabic ? { numberingSystem: 'latn' } : {}),
    }).format(amount);
    return isArabic ? toWesternDigits(formatted) : formatted;
  } catch {
    return toWesternDigits(`${currency} ${amount.toFixed(2)}`);
  }
};

// Currency display with Iran currencyDisplay/digits preferences applied.
export const formatMoney = (
  amount: number,
  currency: string,
  locale = 'en-US',
  prefs?: LocalePreferences,
): string => {
  const { currencyDisplay, digits } = normalizePreferences(prefs);
  const isArabic = locale.startsWith('ar') || locale.includes('-ar');
  const numberingSystem = digits === 'latin' || isArabic ? 'latn' : undefined;
  const targetLocale = isArabic ? enforceLatnLocale(locale) : locale;

  if (currency === IRAN_CURRENCY && currencyDisplay !== 'rial') {
    // 1 Toman = 10 Rial; divide for display only, never for storage.
    const toman = amount / TOMAN_PER_RIAL;
    if (currencyDisplay === 'toman') {
      const out = `${formatNumber(toman, targetLocale, numberingSystem)} تومان`;
      return isArabic ? toWesternDigits(out) : out;
    }
    // toman_short — colloquial shorthand, Persian/Latin suffix by digit mode.
    const out = `${formatNumber(toman, targetLocale, numberingSystem)}${digits === 'latin' ? 'T' : 'ت'}`;
    return isArabic ? toWesternDigits(out) : out;
  }

  if (!currency) {
    const out = formatNumber(amount, targetLocale, numberingSystem);
    return isArabic ? toWesternDigits(out) : out;
  }
  try {
    let formatted = new Intl.NumberFormat(targetLocale, {
      style: 'currency',
      currency,
      currencyDisplay: 'narrowSymbol',
      numberingSystem,
    }).format(amount);
    if (!formatted.includes('¤')) return isArabic ? toWesternDigits(formatted) : formatted;
    formatted = new Intl.NumberFormat(targetLocale, {
      style: 'currency',
      currency,
      currencyDisplay: 'code',
      numberingSystem,
    }).format(amount);
    return isArabic ? toWesternDigits(formatted) : formatted;
  } catch {
    const out = `${currency} ${formatNumber(amount, targetLocale, numberingSystem)}`;
    return isArabic ? toWesternDigits(out) : out;
  }
};

export interface CurrencyUnitAdapter {
  scale: number;
  label: string;
  step: string;
  maxDecimals: number;
  toDisplay: (storedAmount: number) => number;
  toStored: (displayAmount: number) => number;
  formatInput: (displayAmount: number) => string;
}

// Resolves ISO 4217 decimal fraction digits for a currency code, falling back to 2.
export function getCurrencyFractionDigits(currency: string): number {
  if (!currency || typeof currency !== 'string') return 2;
  if (currency === 'IRR') return 2;
  try {
    const formatter = new Intl.NumberFormat('en-US', { style: 'currency', currency });
    return formatter.resolvedOptions().maximumFractionDigits ?? 2;
  } catch {
    return 2;
  }
}

// Resolves the minor-unit factor (e.g. 1 for JPY, 100 for USD) for currency arithmetic.
export function getCurrencyMinorUnitFactor(currency: string): number {
  return Math.pow(10, getCurrencyFractionDigits(currency));
}

// Centralized adapter for input/display conversions across currencies and display preferences.
export const getCurrencyUnitAdapter = (
  currency: string,
  countryCode?: string,
  prefs?: LocalePreferences,
): CurrencyUnitAdapter => {
  const { currencyDisplay, digits } = normalizePreferences(prefs);
  if (currency === IRAN_CURRENCY && currencyDisplay !== 'rial') {
    const label = currencyDisplay === 'toman_short'
      ? (digits === 'latin' ? 'T' : 'ت')
      : 'تومان';
    return {
      scale: 0.1,
      label,
      step: '0.001',
      maxDecimals: 3,
      toDisplay: (storedAmount: number) => Number((storedAmount / TOMAN_PER_RIAL).toFixed(4)),
      toStored: (displayAmount: number) => Number((displayAmount * TOMAN_PER_RIAL).toFixed(2)),
      formatInput: (displayAmount: number) => String(Number(displayAmount.toFixed(3))),
    };
  }

  // Preserve existing Rial test invariant (step: '0.01', maxDecimals: 2)
  if (currency === IRAN_CURRENCY) {
    return {
      scale: 1,
      label: currency,
      step: '0.01',
      maxDecimals: 2,
      toDisplay: (storedAmount: number) => Number(storedAmount.toFixed(2)),
      toStored: (displayAmount: number) => Number(displayAmount.toFixed(2)),
      formatInput: (displayAmount: number) => String(Number(displayAmount.toFixed(2))),
    };
  }

  const decimals = getCurrencyFractionDigits(currency);
  const step = (10 ** -decimals).toFixed(decimals);
  return {
    scale: 1,
    label: currency,
    step,
    maxDecimals: decimals,
    toDisplay: (storedAmount: number) => Number(storedAmount.toFixed(decimals)),
    toStored: (displayAmount: number) => Number(displayAmount.toFixed(decimals)),
    formatInput: (displayAmount: number) => String(Number(displayAmount.toFixed(decimals))),
  };
};

export const formatCurrencyForTenant = (
  amount: number,
  countryCode: string,
  currency: string,
  prefs?: LocalePreferences,
): string => formatMoney(amount, currency, getCountryByCode(countryCode)?.locale ?? 'en-US', prefs);

// Formats a plain number using the given locale's digits and grouping.
export const formatNumber = (value: number, locale = 'en-US', numberingSystem?: string): string => {
  const isArabic = locale.startsWith('ar') || locale.includes('-ar');
  const numSys = isArabic ? 'latn' : numberingSystem;
  const targetLocale = isArabic ? enforceLatnLocale(locale) : locale;
  try {
    const formatted = new Intl.NumberFormat(targetLocale, numSys ? { numberingSystem: numSys } : undefined).format(value);
    return isArabic ? toWesternDigits(formatted) : formatted;
  } catch {
    return String(value);
  }
};

// Formats a plain number using tenant locale and digit preferences.
export const formatNumberForTenant = (
  value: number,
  countryCode: string,
  prefs?: LocalePreferences,
): string => {
  const { digits } = normalizePreferences(prefs);
  const tenantLocale = getCountryByCode(countryCode)?.locale ?? 'en-US';
  const isArabic = tenantLocale.startsWith('ar') || tenantLocale.includes('-ar');
  return formatNumber(
    value,
    tenantLocale,
    digits === 'latin' || isArabic ? 'latn' : undefined,
  );
};

function calendarOption(calendar: CalendarMode): 'gregory' | 'persian' | undefined {
  if (calendar === 'gregorian') return 'gregory';
  if (calendar === 'persian') return 'persian';
  return undefined;
}

// Formats a date with tenant timezone, preferences, and optional UI locale override.
export const formatDateForTenant = (
  date: Date,
  countryCode: string,
  timezone: string,
  prefs?: LocalePreferences,
  options: Intl.DateTimeFormatOptions = {},
  localeOverride?: string,
): string => {
  const { digits, calendar } = normalizePreferences(prefs);
  const tenantLocale = getCountryByCode(countryCode)?.locale || 'en-US';
  const locale = localeOverride || tenantLocale;
  const isArabic = locale.startsWith('ar') || locale.includes('-ar') || tenantLocale.startsWith('ar');
  try {
    // Tenant preferences belong to the tenant profile; resolve defaults before UI override.
    const tenantDateDefaults = new Intl.DateTimeFormat(tenantLocale).resolvedOptions();
    const tenantNumberDefaults = new Intl.NumberFormat(tenantLocale).resolvedOptions();
    const numberingSystem = digits === 'latin' || isArabic ? 'latn' : tenantNumberDefaults.numberingSystem;
    const calendarValue = calendarOption(calendar) || tenantDateDefaults.calendar;
    const targetLocale = isArabic ? enforceLatnLocale(locale) : locale;
    const formatted = new Intl.DateTimeFormat(targetLocale, {
      timeZone: timezone,
      ...(numberingSystem ? { numberingSystem } : {}),
      ...(calendarValue ? { calendar: calendarValue } : {}),
      ...options,
    }).format(date);
    return isArabic ? toWesternDigits(formatted) : formatted;
  } catch {
    return date.toISOString();
  }
};

export const countryName = (code: string): string => {
  try {
    return dn.of(code.toUpperCase()) ?? code;
  } catch {
    return code;
  }
};

// Sourced via native Intl API (offline-first, no bundled tz database).
export const listTimeZones = (): string[] => {
  try {
    const zones = Intl.supportedValuesOf('timeZone');
    return Array.isArray(zones) ? zones.slice().sort() : [];
  } catch {
    // Degrade to empty list if unsupported; selected value remains rendered as fallback.
    return [];
  }
};

// Validates IANA timezone identifier using native Intl.DateTimeFormat (offline-first).
export const isValidTimeZone = (value: unknown): boolean => {
  if (typeof value !== 'string' || value.length === 0 || value.length > 100) return false;
  try {
    new Intl.DateTimeFormat('en-US', { timeZone: value }).format();
    return true;
  } catch {
    return false;
  }
};

export const DEFAULT_COUNTRY_PROFILE = {
  dialCode: '+1',
  locale: 'en-US',
  taxIdLabel: 'Tax ID',
  taxName: 'Tax',
} as const;

// ── Regional snapshot (docs/architecture/regional-settings.md) ───────────────────────────
//
// The country chosen at signup, and the ISO 4217 currency that follows from
// it, are the only source of a store's regional identity. Everything else
// here is derived from that pair via Intl/ISO/IANA conventions — there is no
// default country, and no per-store override of symbol, position, or
// separators. Timezone is the one exception: country.timezone is only the
// fallback, and a valid stored settings.timezone overrides it, for stores in
// multi-zone countries. See docs/reference/product-invariants.md, "Regional settings
// come from signup, never from a fallback".

/** Thrown when a store has no resolvable country or, via the optional `field`,
 * another required regional setting (e.g. timezone). Callers should surface
 * this as a 409, not substitute a default. statusCode lets the many existing
 * `error.statusCode || 500` route catch blocks map it correctly without each
 * needing an explicit instanceof check. */
export class RegionalNotConfiguredError extends Error {
  readonly statusCode = 409;
  constructor(value: unknown, field: string = 'country') {
    super(`Regional settings are not configured (${field}: ${JSON.stringify(value)})`);
    this.name = 'RegionalNotConfiguredError';
  }
}

export interface RegionalSnapshot {
  country: string;
  locale: string;
  currency: string;
  currencySymbol: string;
  currencyPosition: 'prefix' | 'suffix';
  currencyFractionDigits: number;
  decimalSeparator: string;
  groupSeparator: string;
  timezone: string;
  preferences: { currencyDisplay: CurrencyDisplay; digits: DigitMode; calendar: CalendarMode };
}

// Whether the currency symbol renders before or after the amount for this locale/currency pair.
function regionalCurrencyPosition(locale: string, currency: string): 'prefix' | 'suffix' {
  try {
    const parts = new Intl.NumberFormat(locale, { style: 'currency', currency, currencyDisplay: 'narrowSymbol' })
      .formatToParts(1);
    return parts.findIndex((part) => part.type === 'currency') < parts.findIndex((part) => part.type === 'integer')
      ? 'prefix'
      : 'suffix';
  } catch {
    return 'prefix';
  }
}

// Decimal and thousands-group separators for this locale, per CLDR via Intl.
function regionalNumberSeparators(locale: string): { decimalSeparator: string; groupSeparator: string } {
  try {
    const parts = new Intl.NumberFormat(locale).formatToParts(12345.6);
    return {
      decimalSeparator: parts.find((part) => part.type === 'decimal')?.value ?? '.',
      groupSeparator: parts.find((part) => part.type === 'group')?.value ?? '',
    };
  } catch {
    return { decimalSeparator: '.', groupSeparator: ',' };
  }
}

/**
 * Resolves a store's regional identity from its settings. Pure: same
 * settings in, same snapshot out, no I/O. Throws RegionalNotConfiguredError
 * when the store has no resolvable country — callers must not substitute a
 * default rather than handling that.
 */
export function resolveRegionalSnapshot(settings: Record<string, string | undefined>): RegionalSnapshot {
  const country = getCountryByCode(settings.country ?? '');
  if (!country) throw new RegionalNotConfiguredError(settings.country);

  const currency = resolveTenantCurrency(settings.currency, country.code);
  const timezone = isValidTimeZone(settings.timezone) ? (settings.timezone as string) : country.timezone;
  const { decimalSeparator, groupSeparator } = regionalNumberSeparators(country.locale);

  return {
    country: country.code,
    locale: country.locale,
    currency,
    currencySymbol: getCurrencySymbol(currency, country.locale),
    currencyPosition: regionalCurrencyPosition(country.locale, currency),
    currencyFractionDigits: getCurrencyFractionDigits(currency),
    decimalSeparator,
    groupSeparator,
    timezone,
    preferences: {
      currencyDisplay: resolveStoredLocalePreference('currency_display', settings.currency_display, country.code) as CurrencyDisplay,
      digits: resolveStoredLocalePreference('number_digits', settings.number_digits, country.code) as DigitMode,
      calendar: resolveStoredLocalePreference('calendar', settings.calendar, country.code) as CalendarMode,
    },
  };
}

type AmountFormat = Pick<RegionalSnapshot, 'decimalSeparator' | 'groupSeparator' | 'currencySymbol' | 'locale'>;

// True if `digits` either has no grouping at all, or its grouping exactly
// matches what Intl would produce for this locale — catching malformed
// grouping (e.g. "1,00" for en-US, a 2-digit trailing group) instead of
// silently stripping it into a wrong value. Locale-correct by construction
// (en-IN's 2-3-3 groups, not just Western 3s), not a hardcoded pattern.
function hasValidLocaleGrouping(digits: string, format: Pick<AmountFormat, 'groupSeparator' | 'locale'>): boolean {
  if (!format.groupSeparator || !digits.includes(format.groupSeparator)) return true;
  const rawDigits = digits.split(format.groupSeparator).join('');
  if (!/^\d+$/.test(rawDigits)) return false;
  try {
    const regrouped = new Intl.NumberFormat(format.locale, { useGrouping: true, numberingSystem: 'latn' }).format(BigInt(rawDigits));
    return regrouped === digits;
  } catch {
    return false;
  }
}

/**
 * Reduces a locale-formatted amount (as typed, or as pasted from a
 * spreadsheet cell) to plain ASCII decimal-point notation, per the
 * snapshot's own separators — never a hardcoded '.'/','. Strips group
 * separators and one occurrence of the snapshot's own currency symbol;
 * swaps the decimal separator to '.'. Returns null for anything that
 * doesn't reduce to a plain number: unknown text, a repeated or
 * misplaced currency symbol, more than one decimal separator, or
 * grouping that doesn't match this locale's actual pattern.
 */
export function canonicalizeLocalizedAmount(raw: string, format: AmountFormat): string | null {
  const normalizedRaw = normalizeNumericInput(raw);
  let cleaned = String(normalizedRaw ?? '').trim();
  if (!cleaned) return null;

  if (format.currencySymbol) {
    const symbolCount = cleaned.split(format.currencySymbol).length - 1;
    if (symbolCount > 1) return null;
    if (symbolCount === 1) {
      if (!cleaned.startsWith(format.currencySymbol) && !cleaned.endsWith(format.currencySymbol)) return null;
      cleaned = cleaned.split(format.currencySymbol).join('').trim();
    }
  }

  const sign = /^[+-]/.test(cleaned) ? cleaned[0] : '';
  if (sign) cleaned = cleaned.slice(1);

  const decimalParts = format.decimalSeparator ? cleaned.split(format.decimalSeparator) : [cleaned];
  if (decimalParts.length > 2) return null;
  const [integerPart, fractionPart] = decimalParts;

  if (!hasValidLocaleGrouping(integerPart, format)) return null;
  const normalizedInteger = format.groupSeparator ? integerPart.split(format.groupSeparator).join('') : integerPart;
  const normalized = fractionPart !== undefined ? `${normalizedInteger}.${fractionPart}` : normalizedInteger;

  if (!normalized || !/^\d*\.?\d*$/.test(normalized)) return null;
  return sign + normalized;
}

/**
 * Formats an amount for a CSV cell using the snapshot's decimal separator,
 * with ASCII digits and no grouping — CSV numeric fields are not grouped,
 * so canonicalizeLocalizedAmount can read the value straight back. Preserves
 * the value's own precision rather than rounding to currencyFractionDigits:
 * a stored price can carry more precision than its currency's nominal
 * fraction digits (nothing currently enforces that at write time), and
 * rounding on export would silently change the stored value on re-import.
 */
export function formatAmountForCsv(value: number, snapshot: Pick<RegionalSnapshot, 'decimalSeparator'>): string {
  const plain = String(value);
  return snapshot.decimalSeparator === '.' ? plain : plain.replace('.', snapshot.decimalSeparator);
}
