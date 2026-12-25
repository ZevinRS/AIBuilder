import com.google.gson.*;
import java.io.*;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import java.util.stream.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.*;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.*;

/**
 * Asks the game what every block needs around it to stay in place, by trying each block that cares
 * against every possible neighbour. Usage: java -cp (game jar + libraries) Support.java OUT_DIR
 */
public class Support {
    static final Direction[] DIRS = Direction.values(); // down, up, north, south, west, east
    static final BlockPos AT = new BlockPos(0, 64, 0);
    static final BlockState AIR = start();

    static BlockState start() {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        return Blocks.AIR.defaultBlockState();
    }

    /** A world holding one block, one neighbour, and perhaps water beside the block below. */
    static class Tiny implements InvocationHandler {
        BlockState self, other;
        BlockPos where = AT;
        boolean wet;
        int light;
        final LevelReader level = (LevelReader) Proxy.newProxyInstance(Support.class.getClassLoader(), new Class<?>[] {LevelReader.class}, this);

        BlockState get(BlockPos p) {
            if (p.equals(AT)) return self;
            if (other != null && p.equals(where)) return other;
            if (wet && p.getY() == AT.getY() - 1 && Math.abs(p.getX()) + Math.abs(p.getZ()) == 1) return Blocks.WATER.defaultBlockState();
            return AIR;
        }

        public Object invoke(Object proxy, Method m, Object[] a) throws Throwable {
            switch (m.getName()) {
                case "getBlockState": return get((BlockPos) a[0]);
                case "getFluidState": return get((BlockPos) a[0]).getFluidState();
                case "getRawBrightness", "getMaxLocalRawBrightness", "getBrightness": return light;
                case "getHeight": return a == null ? 384 : 0;
                case "getMinY": return -64;
                case "hashCode": return 1;
                case "toString": return "tiny";
            }
            if (m.isDefault()) return InvocationHandler.invokeDefault(proxy, m, a);
            Class<?> r = m.getReturnType();
            return r == boolean.class ? (Object) false : r == int.class ? (Object) 0 : r == float.class ? (Object) 0f : null;
        }

        boolean stays(BlockState s, Direction d, BlockState n) {
            self = s;
            other = n;
            where = d == null ? AT : AT.relative(d);
            if (falls(s)) return !FallingBlock.isFree(get(AT.below()));
            for (int l : new int[] {15, 0}) {
                light = l;
                try {
                    if (s.canSurvive(level, AT)) return true;
                } catch (RuntimeException e) {
                    problems.add(BuiltInRegistries.BLOCK.getKey(s.getBlock()) + ": " + e);
                }
            }
            return false;
        }
    }

    /** The names in a tag file, following the tags it includes. */
    static void read(String kind, String tag, Set<String> into) throws IOException {
        try (InputStream in = Support.class.getClassLoader().getResourceAsStream("data/minecraft/tags/" + kind + "/" + tag + ".json")) {
            if (in == null) throw new FileNotFoundException(kind + " tag " + tag);
            for (JsonElement e : JsonParser.parseReader(new InputStreamReader(in, StandardCharsets.UTF_8)).getAsJsonObject().getAsJsonArray("values")) {
                String v = e.isJsonObject() ? e.getAsJsonObject().get("id").getAsString() : e.getAsString();
                if (v.startsWith("#")) read(kind, v.substring(v.indexOf(':') + 1), into);
                else into.add(v);
            }
        }
    }

    /** Tags normally arrive with a world, so they are put in place by hand. */
    @SuppressWarnings({"unchecked", "rawtypes"})
    static void tags(Registry registry, Class<?> names, String kind) throws Exception {
        Map<Object, Set<Object>> of = new HashMap<>();
        for (Field f : names.getDeclaredFields()) {
            if (!(Modifier.isStatic(f.getModifiers()) && net.minecraft.tags.TagKey.class.isAssignableFrom(f.getType()))) continue;
            f.setAccessible(true);
            var key = (net.minecraft.tags.TagKey<?>) f.get(null);
            Set<String> in = new HashSet<>();
            try {
                read(kind, key.location().getPath(), in);
            } catch (FileNotFoundException e) {
                System.err.println("support: no " + e.getMessage());
            }
            for (String n : in) of.computeIfAbsent(n, k -> new HashSet<>()).add(key);
        }
        Method bind = Holder.Reference.class.getDeclaredMethod("bindTags", Collection.class);
        bind.setAccessible(true);
        for (Object o : registry) bind.invoke(registry.wrapAsHolder(o), of.getOrDefault(registry.getKey(o).toString(), Set.of()));
    }

    static final Set<String> problems = ConcurrentHashMap.newKeySet();
    static final ThreadLocal<Tiny> TINY = ThreadLocal.withInitial(Tiny::new);

    static boolean falls(BlockState s) {
        return s.getBlock() instanceof Fallable && !(s.getBlock() instanceof PointedDripstoneBlock);
    }

    static final Map<Class<?>, Boolean> PICKY = new ConcurrentHashMap<>();

    /** Whether a block has its own rule about where it can be. */
    static boolean picky(Block b) {
        return PICKY.computeIfAbsent(b.getClass(), c -> {
            for (; c != null && c != BlockBehaviour.class; c = c.getSuperclass()) {
                for (Method m : c.getDeclaredMethods()) if (m.getName().equals("canSurvive") && m.getParameterCount() == 3 && !Modifier.isStatic(m.getModifiers())) return true;
            }
            return false;
        });
    }

    static List<Integer> runs(BitSet b) {
        List<Integer> out = new ArrayList<>();
        for (int i = b.nextSetBit(0); i >= 0; ) {
            int e = b.nextClearBit(i);
            out.add(i);
            out.add(e - i);
            i = b.nextSetBit(e);
        }
        return out;
    }

    public static void main(String[] args) throws Exception {
        tags(BuiltInRegistries.BLOCK, net.minecraft.tags.BlockTags.class, "block");
        tags(BuiltInRegistries.FLUID, net.minecraft.tags.FluidTags.class, "fluid");
        List<BlockState> states = new ArrayList<>();
        for (Block b : BuiltInRegistries.BLOCK) states.addAll(b.getStateDefinition().getPossibleStates());
        // Neighbours that no rule can tell apart are tried once.
        Map<List<Object>, BitSet> kinds = new LinkedHashMap<>();
        for (int i = 0; i < states.size(); i++) {
            BlockState s = states.get(i);
            long faces = 0;
            for (Direction d : DIRS) for (SupportType t : SupportType.values()) faces = faces << 1 | (s.isFaceSturdy(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, d, t) ? 1 : 0);
            Object self = picky(s.getBlock()) ? s : s.getBlock();
            kinds.computeIfAbsent(List.of(self, faces, s.getFluidState()), k -> new BitSet()).set(i);
        }
        List<BitSet> groups = List.copyOf(kinds.values());
        int[] picked = IntStream.range(0, states.size()).filter(i -> picky(states.get(i).getBlock()) || falls(states.get(i))).toArray();
        System.err.println("support: " + picked.length + " states against " + groups.size() + " kinds of neighbour");

        // For each state: whether it needs something, then which neighbours hold it (or break it) on each side.
        Map<Integer, List<Object>> found = new ConcurrentHashMap<>();
        Set<String> unknown = ConcurrentHashMap.newKeySet();
        IntStream.of(picked).parallel().forEach(i -> {
            BlockState s = states.get(i);
            Tiny t = TINY.get();
            t.wet = false;
            boolean needs = !t.stays(s, null, null);
            for (boolean wet : s.getBlock() instanceof SugarCaneBlock ? new boolean[] {true} : new boolean[] {false, true}) {
                t.wet = wet;
                List<Object> rule = new ArrayList<>(List.of(needs));
                boolean any = false;
                for (Direction d : DIRS) {
                    BitSet set = new BitSet();
                    for (BitSet g : groups) if (t.stays(s, d, states.get(g.nextSetBit(0))) == needs) set.or(g);
                    any |= !set.isEmpty();
                    rule.add(set);
                }
                if (any) found.put(i, rule);
                if (any || !needs) break;
                if (wet && needs) unknown.add(BuiltInRegistries.BLOCK.getKey(s.getBlock()).toString());
            }
            t.wet = false;
        });

        // Grouping neighbours is a shortcut, so check it against plain trials.
        Random r = new Random(1);
        Tiny t = new Tiny();
        int[] keys = found.keySet().stream().mapToInt(Integer::intValue).sorted().toArray();
        int wrong = 0;
        for (int n = 0; n < 2_000_000; n++) {
            int i = keys[r.nextInt(keys.length)], d = r.nextInt(6), o = r.nextInt(states.size());
            boolean needs = (boolean) found.get(i).get(0);
            boolean said = ((BitSet) found.get(i).get(d + 1)).get(o), is = t.stays(states.get(i), DIRS[d], states.get(o)) == needs;
            if (said != is && !(states.get(i).getBlock() instanceof SugarCaneBlock)) if (wrong++ < 10) System.err.println("support: wrong for " + states.get(i) + " " + DIRS[d] + " " + states.get(o));
        }
        System.err.println("support: " + wrong + " wrong in 2000000 checks; unknown: " + new TreeSet<>(unknown) + "; problems: " + new TreeSet<>(problems));

        Map<BitSet, Integer> sets = new LinkedHashMap<>();
        Map<List<Object>, BitSet> rules = new LinkedHashMap<>();
        for (int i : keys) rules.computeIfAbsent(found.get(i), k -> new BitSet()).set(i);
        JsonArray outRules = new JsonArray();
        Gson gson = new Gson();
        for (var e : rules.entrySet()) {
            JsonObject o = new JsonObject();
            o.addProperty("needs", (boolean) e.getKey().get(0));
            JsonArray sides = new JsonArray();
            for (int d = 1; d <= 6; d++) {
                BitSet b = (BitSet) e.getKey().get(d);
                sides.add(b.isEmpty() ? -1 : sets.computeIfAbsent(b, k -> sets.size()));
            }
            o.add("sides", sides);
            o.add("states", gson.toJsonTree(runs(e.getValue())));
            outRules.add(o);
        }
        JsonObject root = new JsonObject();
        root.addProperty("states", states.size());
        root.add("sets", gson.toJsonTree(sets.keySet().stream().map(Support::runs).toList()));
        root.add("rules", outRules);
        Path p = Path.of(args[0]).resolve("support.json");
        Files.createDirectories(p.getParent());
        Files.writeString(p, gson.toJson(root), StandardCharsets.UTF_8);
        System.err.println("support: " + rules.size() + " rules, " + sets.size() + " sets, " + Files.size(p) / 1024 + " KiB");
        System.exit(0);
    }
}
