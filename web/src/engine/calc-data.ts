import { Generations, toID } from '@smogon/calc';

type Generation = ReturnType<typeof Generations.get>;
type Data = { readonly id: string; readonly name: string };
type Table<T extends Data> = {
  get(id: string): T | undefined;
  [Symbol.iterator](): IterableIterator<T>;
};

/**
 * Lo que trae Pokémon Champions desde el reglamento M-D y @smogon/calc 0.12 aún no tiene en su
 * "generación 0". Sale de la lista de Champions de Showdown (teambuilder-tables.js). Todo existe
 * ya en los datos de Escarlata/Púrpura de la librería, así que se copia de ahí: las mismas
 * estadísticas, tipos, pesos y potencias que usa Showdown. Cuando la librería los incluya, esta
 * lista sobra y se puede borrar.
 */
const M_D = {
  species: [
    'Cobalion',
    'Cryogonal',
    'Dondozo',
    'Flamigo',
    'Flygon',
    'Grafaiai',
    'Greninja-Bond',
    'Grumpig',
    'Heatran',
    'Heatran-Mega',
    'Kecleon',
    'Latias',
    'Latias-Mega',
    'Latios',
    'Latios-Mega',
    'Porygon-Z',
    'Regice',
    'Regidrago',
    'Regieleki',
    'Regigigas',
    'Regirock',
    'Registeel',
    'Seviper',
    'Tatsugiri',
    'Tatsugiri-Curly-Mega',
    'Tatsugiri-Droopy',
    'Tatsugiri-Droopy-Mega',
    'Tatsugiri-Stretchy',
    'Tatsugiri-Stretchy-Mega',
    'Terrakion',
    'Virizion',
    'Zangoose',
  ],
  items: [
    'Adrenaline Orb',
    'Assault Vest',
    'Choice Band',
    'Choice Specs',
    'Flame Orb',
    'Heatranite',
    'Latiasite',
    'Latiosite',
    'Mirror Herb',
    'Tatsugirinite',
    'Toxic Orb',
    'Weakness Policy',
  ],
  moves: [
    'Conversion',
    'Conversion 2',
    'Crush Grip',
    'Doodle',
    'Dragon Energy',
    'Luster Purge',
    'Magma Storm',
    'Mist Ball',
    'Order Up',
    'Thunder Cage',
  ],
  abilities: [
    'Battle Bond',
    'Color Change',
    'Commander',
    'Costar',
    'Download',
    "Dragon's Maw",
    'Slow Start',
    'Storm Drain',
    'Toxic Boost',
    'Transistor',
    'Water Compaction',
    'Water Veil',
  ],
};

/** Habilidades nuevas de Champions, que la librería no tiene en ninguna generación. */
const NEW_ABILITIES = ['Special Order'];

/**
 * Las megas nuevas tienen su propia habilidad en Champions; en los datos de Escarlata/Púrpura de
 * la librería llevan la de la forma base. Valores de Showdown (pokedex.json).
 */
const MEGA_ABILITIES: Readonly<Record<string, string>> = {
  'Heatran-Mega': 'Water Compaction',
  'Tatsugiri-Curly-Mega': 'Special Order',
  'Tatsugiri-Droopy-Mega': 'Special Order',
  'Tatsugiri-Stretchy-Mega': 'Special Order',
};

/** Busca primero en la tabla de la librería y, si no está, en lo añadido. */
function withExtra<T extends Data>(base: Table<T>, extra: readonly T[]): Table<T> {
  const added = new Map<string, T>();
  for (const entry of extra) if (!base.get(entry.id)) added.set(entry.id, entry);
  return {
    get: (id) => base.get(id) ?? added.get(id),
    *[Symbol.iterator]() {
      yield* base;
      yield* added.values();
    },
  };
}

function fromSV<T extends Data>(table: Table<T>, names: readonly string[]): T[] {
  return names.map((name) => {
    const entry = table.get(toID(name));
    if (!entry) throw new Error(`@smogon/calc no tiene ${name}`);
    return entry;
  });
}

/** La generación de Champions de la librería con lo que le falta de M-D. */
export function championsGeneration(): Generation {
  const base = Generations.get(0);
  const sv = Generations.get(9);

  const known = new Set([...base.species].map((s) => s.name as string));
  for (const name of M_D.species) known.add(name);
  const species = fromSV(sv.species, M_D.species).map((s) => {
    const ability = MEGA_ABILITIES[s.name];
    return {
      ...s,
      // Solo las formas que también existen en Champions (sin Tatsugiri de otras generaciones).
      ...(s.otherFormes && { otherFormes: s.otherFormes.filter((f) => known.has(f)) }),
      ...(ability && { abilities: { 0: ability } }),
    } as typeof s;
  });

  const abilities = [
    ...fromSV(sv.abilities, M_D.abilities),
    ...NEW_ABILITIES.map(
      (name) =>
        ({ kind: 'Ability', id: toID(name), name }) as ReturnType<typeof sv.abilities.get> & Data,
    ),
  ];

  return {
    num: base.num,
    types: base.types,
    natures: base.natures,
    species: withExtra(base.species, species),
    items: withExtra(base.items, fromSV(sv.items, M_D.items)),
    moves: withExtra(base.moves, fromSV(sv.moves, M_D.moves)),
    abilities: withExtra(base.abilities, abilities),
  } as Generation;
}
