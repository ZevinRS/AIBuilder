// Reads an exported world folder with the game's own code. Pass the folder.
import com.mojang.serialization.Lifecycle;
import java.nio.file.*;
import java.util.*;
import net.minecraft.core.*;
import net.minecraft.core.registries.*;
import net.minecraft.nbt.*;
import net.minecraft.world.level.*;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.storage.*;
import net.minecraft.world.level.storage.*;

public class WorldCheck {
    public static void main(String[] a) throws Exception {
        net.minecraft.SharedConstants.tryDetectVersion();
        net.minecraft.server.Bootstrap.bootStrap();
        Path dir = Path.of(a[0]);
        var world = net.minecraft.data.registries.VanillaRegistries.createWorldLookup();
        var ops = world.createSerializationContext(NbtOps.INSTANCE);
        var level = NbtIo.readCompressed(dir.resolve("level.dat"), NbtAccounter.unlimitedHeap()).getCompoundOrEmpty("Data");
        System.out.println("spawn " + LevelData.RespawnData.CODEC.parse(ops, level.get("spawn")));
        System.out.println("settings " + LevelSettings.parse(new com.mojang.serialization.Dynamic<>(ops, level), WorldDataConfiguration.DEFAULT));
        for (var e : Map.of("world_gen_settings", net.minecraft.world.level.levelgen.WorldGenSettings.CODEC, "game_rules", net.minecraft.world.level.gamerules.GameRules.codec(net.minecraft.world.flag.FeatureFlags.VANILLA_SET)).entrySet()) {
            var tag = NbtIo.readCompressed(dir.resolve("data/minecraft/" + e.getKey() + ".dat"), NbtAccounter.unlimitedHeap()).get("data");
            var r = e.getValue().parse(ops, tag);
            System.out.println(e.getKey() + (r.isSuccess() ? " ok" : " BAD " + r.error().get().message()));
        }
        var biomes = new MappedRegistry<Biome>(Registries.BIOME, Lifecycle.stable());
        world.lookupOrThrow(Registries.BIOME).listElements().forEach(h -> biomes.register(h.key(), h.value(), RegistrationInfo.BUILT_IN));
        biomes.freeze();
        var factory = PalettedContainerFactory.create(biomes);
        var height = LevelHeightAccessor.create(-64, 384);
        int chunks = 0, tiles = 0, entities = 0, bad = 0;
        long blocks = 0;
        var seen = new TreeSet<String>();
        Path home = dir.resolve("dimensions/minecraft/overworld");
        for (String kind : new String[] {"region", "entities"}) {
            var info = new RegionStorageInfo("check", Level.OVERWORLD, kind);
            try (var store = new RegionFileStorage(info, home.resolve(kind), false); var files = Files.list(home.resolve(kind))) {
                for (Path f : files.toList()) {
                    String[] n = f.getFileName().toString().split("\\.");
                    for (int i = 0; i < 1024; i++) {
                        var at = new ChunkPos(Integer.parseInt(n[1]) * 32 + i % 32, Integer.parseInt(n[2]) * 32 + i / 32);
                        CompoundTag tag = store.read(at);
                        if (tag == null) continue;
                        if (kind.equals("entities")) {
                            for (Tag t : tag.getListOrEmpty("Entities")) {
                                var id = ((CompoundTag) t).getStringOr("id", "?");
                                seen.add(id);
                                if (BuiltInRegistries.ENTITY_TYPE.getOptional(net.minecraft.resources.Identifier.parse(id)).isEmpty()) bad++;
                                entities++;
                            }
                            continue;
                        }
                        var c = SerializableChunkData.parse(height, factory, tag);
                        if (c == null || !c.chunkPos().equals(at)) { bad++; continue; }
                        chunks++;
                        for (var s : c.sectionData()) {
                            if (s.chunkSection() == null) continue;
                            for (int k = 0; k < 4096; k++) if (!s.chunkSection().getBlockState(k & 15, k >> 8, k >> 4 & 15).isAir()) blocks++;
                            s.chunkSection().getBiomes().getAll(b -> seen.add(b.getRegisteredName()));
                        }
                        for (var t : c.blockEntities()) {
                            var p = new BlockPos(t.getIntOr("x", 0), t.getIntOr("y", 0), t.getIntOr("z", 0));
                            var s = c.sectionData().stream().filter(q -> q.y() == p.getY() >> 4).findFirst().get().chunkSection().getBlockState(p.getX() & 15, p.getY() & 15, p.getZ() & 15);
                            var made = net.minecraft.world.level.block.entity.BlockEntity.loadStatic(p, s, t, world);
                            if (made == null) { bad++; System.out.println("BAD " + t); }
                            tiles++;
                        }
                    }
                }
            } catch (NoSuchFileException e) {
                System.out.println("no " + kind);
            }
        }
        System.out.println("chunks " + chunks + " blocks " + blocks + " block entities " + tiles + " entities " + entities + " bad " + bad + " " + seen);
        System.exit(0);
    }
}
