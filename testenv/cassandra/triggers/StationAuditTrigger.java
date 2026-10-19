package hu.wds.waterdata;

import java.util.Collection;
import java.util.Collections;
import java.util.Date;
import java.util.Map;
import java.util.TreeMap;

import org.apache.cassandra.db.Mutation;
import org.apache.cassandra.db.partitions.Partition;
import org.apache.cassandra.db.partitions.PartitionUpdate;
import org.apache.cassandra.db.rows.Cell;
import org.apache.cassandra.db.rows.ColumnData;
import org.apache.cassandra.db.rows.Row;
import org.apache.cassandra.db.rows.Unfiltered;
import org.apache.cassandra.db.rows.UnfilteredRowIterator;
import org.apache.cassandra.schema.Schema;
import org.apache.cassandra.schema.TableMetadata;
import org.apache.cassandra.triggers.ITrigger;
import org.apache.cassandra.utils.TimeUUID;

// Writes the new values of every changed `stations` row to `station_audit`.
public class StationAuditTrigger implements ITrigger
{
    public Collection<Mutation> augment(Partition update)
    {
        TableMetadata audit = Schema.instance.getTableMetadata(update.metadata().keyspace, "station_audit");
        if (audit == null)
            return null;

        Object stationId = update.metadata().partitionKeyType.compose(update.partitionKey().getKey());
        PartitionUpdate.SimpleBuilder builder = PartitionUpdate.simpleBuilder(audit, stationId);
        if (!update.partitionLevelDeletion().isLive())
            builder.row(TimeUUID.Generator.nextTimeUUID()).add("changed_at", new Date()).add("operation", "delete");

        try (UnfilteredRowIterator rows = update.unfilteredIterator())
        {
            while (rows.hasNext())
            {
                Unfiltered unfiltered = rows.next();
                if (!unfiltered.isRow())
                    continue;
                Row row = (Row) unfiltered;
                Map<String, String> values = new TreeMap<>();
                for (ColumnData data : row)
                {
                    if (!data.column().isSimple())
                        continue;
                    Cell<?> cell = (Cell<?>) data;
                    values.put(data.column().name.toString(),
                               cell.isTombstone() ? "null" : data.column().type.getString(cell.buffer()));
                }
                builder.row(TimeUUID.Generator.nextTimeUUID())
                       .add("changed_at", new Date())
                       .add("operation", row.deletion().isLive() ? "upsert" : "delete")
                       .add("new_values", values);
            }
        }
        return Collections.singletonList(builder.buildAsMutation());
    }
}
